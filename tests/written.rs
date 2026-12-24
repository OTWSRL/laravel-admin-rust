//! A formatted text is safe to show only as it was written, whoever wrote it. A database can
//! store something else: MySQL and MariaDB cut a text that doesn't fit its column or its
//! character set, outside strict mode and, for some statements, in it; a column in some
//! character sets keeps another character in place of one it can't hold. So a formatted text is
//! read back where it was written (`stored_as_written`), and a resource that doesn't do that is
//! handed none at all, from anyone, on any database.

mod common;

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;

use common::*;
use laravel::config::database::Database;
use laravel::db::{self, SqlSafeStr};
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Values, filter_html,
    stored_as_written,
};
use serde_json::Value;

/// How a clip's row is written.
#[derive(Clone, Copy, Default, PartialEq)]
enum Insert {
    #[default]
    Plain,
    /// The framework's `insert_or_ignore`: `insert ignore` on MySQL and MariaDB, where it makes
    /// a warning of an error, in strict mode too.
    Ignoring,
}

/// Clips, kept in a table: a title, a teaser in a `varchar(255)` and a body in a `TEXT`.
#[derive(Clone, Default)]
struct Clips {
    /// Whether the resource reads back what it wrote, as the README tells one to.
    checks: bool,
    insert: Insert,
    /// Whether the body is kept in `folded`, the column in `tis620`, and not in `body`.
    folded: bool,
    /// The statement that puts the connection this resource writes on into another mode than
    /// the rest of the pool has, and the one that puts it back: a pool whose connections differ.
    other_mode: Option<(&'static str, &'static str)>,
    /// The same, for every fourth save only and never put back: a pool that comes to differ
    /// while it is used.
    now_and_then: Option<&'static str>,
    saves: Arc<Mutex<usize>>,
    /// A teaser that somebody else stores in every row while a save is on its way: after the
    /// admin read the record, and before this resource holds the row.
    meanwhile: Option<&'static str>,
    /// The screen's address, where it is not `clips`: a second screen over the same table.
    named: Option<&'static str>,
}

impl Clips {
    fn checking() -> Self {
        Self {
            checks: true,
            ..Self::default()
        }
    }

    /// Writes a clip and, where the resource checks, reads back each formatted text the
    /// statement names.
    async fn write(&self, id: Option<i64>, values: &Values) -> laravel::Result<i64> {
        let nth = {
            let mut saves = self.saves.lock().unwrap_or_else(PoisonError::into_inner);
            *saves += 1;
            *saves
        };
        let (checks, insert, other_mode, now_and_then) = (self.checks, self.insert, self.other_mode, self.now_and_then);
        let body_in = if self.folded { "folded" } else { "body" };
        if let Some(teaser) = self.meanwhile {
            db::table("clips").update(db::values! { teaser: teaser }).await?;
        }
        db::transaction(async |tx| {
            if let Some((set, _)) = other_mode {
                tx.query(set).statement().await?;
            }
            if let Some(set) = now_and_then.filter(|_| nth % 4 == 0) {
                tx.query(set).statement().await?;
            }
            // What the README tells a resource that stores a formatted text. An update holds the
            // row, and names a text only where the row holds another; an add names each.
            let held: Option<(String, String)> = match id {
                Some(id) => {
                    db::table("clips")
                        .filter(db::col("id").eq(id))
                        .select(["teaser", body_in])
                        .lock_for_update()
                        .first()
                        .await?
                }
                None => None,
            };
            let named = [("teaser", "teaser", "Teaser"), ("body", body_in, "Body")].map(|(key, column, label)| {
                let row_holds = held
                    .as_ref()
                    .map(|held| if key == "teaser" { &held.0 } else { &held.1 });
                (row_holds != Some(&values[key])).then_some((key, column, label))
            });
            let mut row = db::values! { title: values["title"].clone() };
            for (key, column, _) in named.iter().flatten() {
                row = row.set(column, values[*key].clone());
            }
            if id.is_none() && body_in == "folded" {
                row = row.set("body", "");
            }
            let id = match (id, insert) {
                (Some(id), _) => {
                    db::table("clips").filter(db::col("id").eq(id)).update(row).await?;
                    id
                }
                (None, Insert::Plain) => db::table("clips").insert_get_id(row, "id").await?,
                (None, Insert::Ignoring) => {
                    db::table("clips").insert_or_ignore(row).await?;
                    tx.query("select max(id) from clips")
                        .scalar::<i64>()
                        .await?
                        .unwrap_or_default()
                }
            };
            // Each formatted text the statement named is read back.
            let mut not_kept = None;
            for (key, column, label) in named.into_iter().flatten() {
                if checks
                    && not_kept.is_none()
                    && !stored_as_written(tx, "clips", column, "id", id, &values[key]).await?
                {
                    not_kept = Some(Invalid::not_as_written(key, label));
                }
            }
            // The connection goes back to its pool as it came.
            if let Some((_, back)) = other_mode {
                tx.query(back).statement().await?;
            }

            // An error ends the transaction, and the row with it.
            not_kept.map_or(Ok(id), |invalid| Err(invalid.into()))
        })
        .await
    }
}

impl Resource for Clips {
    fn slug(&self) -> &str {
        self.named.unwrap_or("clips")
    }

    fn label(&self) -> &str {
        "Clips"
    }

    fn noun(&self) -> (&str, &str) {
        ("clip", "clips")
    }

    fn capability(&self, _: Action<'_>) -> &str {
        "access_admin"
    }

    fn columns(&self) -> Vec<Column> {
        vec![Column::new("title", "Title")]
    }

    async fn fields(&self, _: &Request, _: Option<&str>) -> laravel::Result<Vec<Field>> {
        Ok(vec![
            Field::text("title", "Title").required(),
            Field::rich_text("teaser", "Teaser"),
            Field::rich_text("body", "Body").max(200_000),
        ])
    }

    fn creatable(&self) -> bool {
        true
    }

    fn editable(&self) -> bool {
        true
    }

    async fn list(&self, _: &Request, _: &ListQuery) -> laravel::Result<Listing> {
        Ok(Listing {
            total: 0,
            rows: Vec::new(),
        })
    }

    async fn find(&self, _: &Request, id: &str) -> laravel::Result<Option<Values>> {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(None);
        };
        let row = db::table("clips")
            .filter(db::col("id").eq(id))
            .select(["title", "teaser", "body"])
            .first()
            .await?;

        Ok(row.map(|row: (String, String, String)| {
            Values::from([
                ("title".to_owned(), row.0),
                ("teaser".to_owned(), row.1),
                ("body".to_owned(), row.2),
            ])
        }))
    }

    fn checks_what_it_stored(&self) -> bool {
        self.checks
    }

    async fn create(&self, _: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        Ok(Ok(self.write(None, values).await?.to_string()))
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(None);
        };
        self.write(Some(id), values).await?;

        Ok(Some(Ok(())))
    }
}

/// Whether the tests run on a server that can shorten a text: MySQL or MariaDB.
fn can_shorten() -> bool {
    matches!(database().0.as_str(), "mysql" | "mariadb")
}

/// How many statements a resource that checks runs to read one text back: one on every server,
/// none on SQLite, which keeps what it is handed.
fn reads_back() -> usize {
    usize::from(database().0 != "sqlite")
}

/// An application with the clips. `first` is run on every connection of its pool as it opens,
/// where the server is one that can shorten a text.
fn with(first: &[&'static str], clips: Clips) -> Application {
    let first = first.to_vec();
    bare()
        .with_config(move |config, _| {
            for connection in config.section_mut::<Database>().connections.values_mut() {
                for statement in first.iter().filter(|_| can_shorten()) {
                    connection.init_sql.push(statement.into_sql_str());
                }
            }
        })
        .with_services(move |app| {
            app.admin().resource(clips.clone());
            // A second screen that checks nothing, for what is said of each screen.
            app.admin().resource(Clips {
                named: Some("scraps"),
                ..Clips::default()
            });
        })
        .create()
}

/// Puts a connection outside strict mode, and into it.
const LOOSE: &str = "set session sql_mode = ''";
const STRICT: &str = "set session sql_mode = 'STRICT_TRANS_TABLES'";

/// What the form at `path` says is wrong with `field`, read as the person sees it.
async fn problem(app: &Application, session: &TestResponse, path: &str, field: &str) -> Value {
    inertia(app, session, path).await["props"]["errors"][field].clone()
}

const UNCHECKED: &str = "Teaser can't be saved as formatted text on this screen yet: nothing here checks that the \
                         database stored the text as it was written, and formatted text that is cut short or changed \
                         isn't safe to show. The site's developer has to add that check (`stored_as_written`, and the \
                         answer yes in `checks_what_it_stored`).";

fn not_as_written(label: &str) -> String {
    format!(
        "{label} was not saved: the database could not store this text as it was written. It is too long for where \
         it is kept, or has a character that can't be kept there, and formatted text that is cut short or changed \
         isn't safe to show."
    )
}

/// Every statement run since the last `take`.
#[derive(Clone, Default)]
struct Statements(Arc<Mutex<Vec<String>>>);

impl Statements {
    fn listen() -> Self {
        let statements = Self::default();
        let seen = statements.clone();
        db::listen(move |query| {
            seen.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(query.sql.clone());
        });

        statements
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// How many of the statements since the last look read a text's checksum back.
    fn read_back(&self) -> usize {
        self.take()
            .iter()
            .filter(|sql| sql.contains("sha2(") || sql.contains("sha256("))
            .count()
    }
}

/// A text of 311 characters whose link stands where a `varchar(255)` ends: cut there, the tag
/// the filter wrote is left open in the middle of its address.
fn long_teaser() -> String {
    format!(
        "<p>{}</p><p><a href=\"/{}\">read on</a></p>",
        "a".repeat(180),
        "b".repeat(100)
    )
}

const SHORT: &str = "<p>Short <em>and</em> sweet</p>";

async fn add(app: &Application, session: &TestResponse, teaser: &str, body: &str) -> TestResponse {
    app.post("/admin/clips")
        .with_cookies_from(session)
        .form([
            ("values[title]", "A clip"),
            ("values[teaser]", teaser),
            ("values[body]", body),
        ])
        .await
}

async fn teasers() -> laravel::Result<Vec<String>> {
    db::table("clips").order_by(db::col("id").asc()).pluck("teaser").await
}

async fn bodies() -> laravel::Result<Vec<String>> {
    db::table("clips").order_by(db::col("id").asc()).pluck("body").await
}

/// Runs `futures` at once, on this task, and hands back what each answered.
async fn at_once<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<_> = futures.into_iter().map(Box::pin).collect();
    let mut answers: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|context| {
        let mut waiting = false;
        for (future, answer) in futures.iter_mut().zip(answers.iter_mut()) {
            if answer.is_none() {
                match future.as_mut().poll(context) {
                    Poll::Ready(given) => *answer = Some(given),
                    Poll::Pending => waiting = true,
                }
            }
        }
        if waiting { Poll::Pending } else { Poll::Ready(()) }
    })
    .await;

    answers.into_iter().flatten().collect()
}

/// The rule asks nothing of any server and nothing about the person: a resource that doesn't
/// read back what it wrote is handed no formatted text, from anyone, whatever the database.
#[laravel::test]
async fn a_formatted_text_is_refused_where_nothing_checks_what_was_stored() -> laravel::Result<()> {
    keep_the_log();
    let app = with(&[], Clips::default());
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Dev", "subscriber").await?;
        let (adas, devs) = (enter(&app, "Ada").await, enter(&app, "Dev").await);
        let statements = Statements::listen();
        logged("");

        // Someone whose HTML is filtered and someone who writes any HTML: a long text, and a
        // short one that would fit anywhere.
        for session in [&devs, &adas] {
            for teaser in [long_teaser(), SHORT.to_owned()] {
                statements.take();
                let answer = add(&app, session, &teaser, "").await;
                answer.assert_redirect_to("/admin/clips/new");
                let ran = statements.take();
                // The signed-in person and their grants, as for any save: the refusal asks nothing.
                assert_eq!(ran.len(), 2, "{ran:?}");
                assert_eq!(problem(&app, &answer, "/admin/clips/new", "teaser").await, UNCHECKED);
            }
        }
        assert_eq!(teasers().await?, Vec::<String>::new(), "nothing is stored");
        // The developer is told what to add, once for the screen, however many saves met it.
        let said = logged("doesn't check what its database stored");
        assert_eq!(said.len(), 1, "{said:?}");
        for word in [
            "screen=\"clips\"",
            "stored_as_written(tx, table, column, key, id, text)",
            "Invalid::not_as_written(key, label)",
            "fn checks_what_it_stored(&self) -> bool { true }",
        ] {
            assert!(said[0].contains(word), "{word}: {said:?}");
        }
        // Another screen that checks nothing is named too, inside the same minute, and once.
        for _ in 0..3 {
            app.post("/admin/scraps")
                .with_cookies_from(&devs)
                .form([
                    ("values[title]", "A scrap"),
                    ("values[teaser]", SHORT),
                    ("values[body]", ""),
                ])
                .await
                .assert_redirect_to("/admin/scraps/new");
        }
        add(&app, &devs, SHORT, "").await.assert_redirect_to("/admin/clips/new");
        let said = logged("doesn't check what its database stored");
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("screen=\"scraps\""), "{said:?}");

        // A form with no formatted text in it is saved,
        add(&app, &devs, "", "").await.assert_redirect_to("/admin/clips");
        // and so is a text sent back as the record holds it, by either of them.
        let id: i64 = db::table("clips").min("id").await?.expect("the clip");
        db::table("clips")
            .filter(db::col("id").eq(id))
            .update(db::values! { teaser: "<p>As it was stored</p>" })
            .await?;
        let path = format!("/admin/clips/{id}/edit");
        let save = |session: &TestResponse, title: &'static str, teaser: &'static str| {
            app.put(&path).with_cookies_from(session).form([
                ("values[title]", title),
                ("values[teaser]", teaser),
                ("values[body]", ""),
            ])
        };
        for (session, title) in [(&devs, "Dev's title"), (&adas, "Ada's title")] {
            save(session, title, "<p>As it was stored</p>")
                .await
                .assert_redirect_to(&path);
            assert_eq!(
                db::table("clips")
                    .filter(db::col("id").eq(id))
                    .value::<String>("title")
                    .await?,
                Some(title.to_owned())
            );
            // Changed, it is a text the save writes, and refused.
            let answer = save(session, title, "<p>Changed</p>").await;
            answer.assert_redirect_to(&path);
            assert_eq!(problem(&app, &answer, &path, "teaser").await, UNCHECKED);
            assert_eq!(teasers().await?[0], "<p>As it was stored</p>");
        }
        // However it ends: a text an earlier version stored cut stops nobody from saving a title.
        let cut = "<p>One</p><p><a href=\"/somewhere";
        db::table("clips")
            .filter(db::col("id").eq(id))
            .update(db::values! { teaser: cut })
            .await?;
        for (session, title) in [(&devs, "Dev's again"), (&adas, "Ada's again")] {
            app.put(&path)
                .with_cookies_from(session)
                .form([("values[title]", title), ("values[teaser]", cut), ("values[body]", "")])
                .await
                .assert_redirect_to(&path);
            assert_eq!(teasers().await?[0], cut);
        }

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_resource_that_checks_reads_back_each_formatted_text_it_wrote() -> laravel::Result<()> {
    let app = with(&[], Clips::checking());
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Dev", "subscriber").await?;
        let (adas, devs) = (enter(&app, "Ada").await, enter(&app, "Dev").await);
        let statements = Statements::listen();

        statements.take();
        add(&app, &devs, SHORT, "").await.assert_redirect_to("/admin/clips");
        assert_eq!(statements.read_back(), reads_back(), "one statement for one text");
        add(&app, &devs, SHORT, "<p>A body</p>")
            .await
            .assert_redirect_to("/admin/clips");
        assert_eq!(statements.read_back(), 2 * reads_back(), "and one for each of two");
        assert_eq!(teasers().await?, [SHORT, SHORT]);

        // Someone who writes any HTML is read back like anyone: what the row holds of their
        // text is shown beside everyone else's. No text at all is not read back.
        add(&app, &adas, "<p>An administrator's</p>", "")
            .await
            .assert_redirect_to("/admin/clips");
        assert_eq!(statements.read_back(), reads_back());
        add(&app, &devs, "", "").await.assert_redirect_to("/admin/clips");
        assert_eq!(statements.read_back(), 0);

        // Sent back as it is stored, a text is no text the save writes, for either of them;
        // changed, it is read back again.
        let id: i64 = db::table("clips").min("id").await?.expect("the clip");
        let path = format!("/admin/clips/{id}/edit");
        let save = |session: &TestResponse, teaser: &'static str| {
            app.put(&path).with_cookies_from(session).form([
                ("values[title]", "Another title"),
                ("values[teaser]", teaser),
                ("values[body]", ""),
            ])
        };
        statements.take();
        for session in [&devs, &adas] {
            save(session, SHORT).await.assert_redirect_to(&path);
            assert_eq!(statements.read_back(), 0, "a text kept as stored is not read back");
        }
        save(&devs, "<p>Changed</p>").await.assert_redirect_to(&path);
        assert_eq!(statements.read_back(), reads_back());
        save(&adas, "<p>Changed <script>again()</script></p>")
            .await
            .assert_redirect_to(&path);
        assert_eq!(statements.read_back(), reads_back());
        assert_eq!(teasers().await?[0], "<p>Changed <script>again()</script></p>");

        Ok(())
    })
    .await
}

/// Round five's finding: the rule read back what a filtered person saved and not what an
/// Editor or an Administrator saved. An editor who changes a filtered person's stored text saves
/// a text that holds that person's markup; where the database cut it, it ended inside a tag
/// they wrote, and their next text finished it. Whoever saves, the text is read back.
#[laravel::test]
async fn a_change_by_someone_who_writes_any_html_is_read_back_too() -> laravel::Result<()> {
    let app = with(&[LOOSE], Clips::checking());
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Dev", "subscriber").await?;
        let (adas, devs) = (enter(&app, "Ada").await, enter(&app, "Dev").await);

        // The subscriber's text fits its `varchar(255)`: 250 characters, nearly all of them a tag.
        let first = format!(
            "<p>My first post.</p><p><a href=\"/{}\">read on</a></p>",
            "b".repeat(173)
        );
        add(&app, &devs, &first, "").await.assert_redirect_to("/admin/clips");
        let stored = teasers().await?.remove(0);
        assert_eq!(stored.chars().count(), 250);

        // The administrator puts a sentence in front of it and saves.
        let id: i64 = db::table("clips").min("id").await?.expect("the clip");
        let path = format!("/admin/clips/{id}/edit");
        let longer = format!("<p>Reviewed by the editor.</p>{stored}");
        let answer = app
            .put(&path)
            .with_cookies_from(&adas)
            .form([
                ("values[title]", "Reviewed"),
                ("values[teaser]", longer.as_str()),
                ("values[body]", ""),
            ])
            .await;
        if can_shorten() {
            // The server would keep 255 characters of it, ending inside the link's tag.
            answer.assert_redirect_to(&path);
            assert_eq!(problem(&app, &answer, &path, "teaser").await, not_as_written("Teaser"));
        } else if database().0 == "postgres" {
            answer.assert_server_error();
        } else {
            answer.assert_redirect_to(&path);
            db::table("clips")
                .filter(db::col("id").eq(id))
                .update(db::values! { teaser: stored.clone(), title: "A clip" })
                .await?;
        }
        assert_eq!(teasers().await?, std::slice::from_ref(&stored), "the row is as it was");
        assert_eq!(
            db::table("clips").value::<String>("title").await?,
            Some("A clip".to_owned())
        );

        // Their own long text is not stored cut either: nobody's is.
        let own = format!("<p>{}</p><script>mine()</script>", "c".repeat(300));
        let answer = add(&app, &adas, &own, "").await;
        if can_shorten() {
            answer.assert_redirect_to("/admin/clips/new");
            assert_eq!(
                problem(&app, &answer, "/admin/clips/new", "teaser").await,
                not_as_written("Teaser")
            );
            assert_eq!(teasers().await?, [stored]);
        }

        Ok(())
    })
    .await
}

/// Round three's finding: outside strict mode MySQL and MariaDB store the beginning of a text
/// that doesn't fit. Read back, it is not what was written, and the save is undone. A text that
/// fits is saved there like anywhere else.
#[laravel::test]
async fn a_text_the_database_cut_is_not_kept() -> laravel::Result<()> {
    let app = with(&[LOOSE], Clips::checking());
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;

        let answer = add(&app, &devs, &long_teaser(), "").await;
        if can_shorten() {
            answer.assert_redirect_to("/admin/clips/new");
            assert_eq!(
                problem(&app, &answer, "/admin/clips/new", "teaser").await,
                not_as_written("Teaser")
            );
            assert_eq!(teasers().await?, Vec::<String>::new(), "nothing of it is kept");
        } else if database().0 == "postgres" {
            // PostgreSQL refuses a text longer than its column, whatever anyone asks it.
            answer.assert_server_error();
            assert_eq!(teasers().await?, Vec::<String>::new());
        } else {
            // SQLite has no length to a column.
            answer.assert_redirect_to("/admin/clips");
            assert_eq!(teasers().await?, [filter_html(&long_teaser())]);
            db::table("clips").delete().await?;
        }

        // A body past what a `TEXT` holds, under a limit raised past it.
        let long_body = format!("<p>{}</p>", "<a href=\"/somewhere\">on</a> ".repeat(2_000));
        let answer = add(&app, &devs, SHORT, &long_body).await;
        if can_shorten() {
            answer.assert_redirect_to("/admin/clips/new");
            assert_eq!(
                problem(&app, &answer, "/admin/clips/new", "body").await,
                not_as_written("Body")
            );
            assert_eq!(bodies().await?, Vec::<String>::new());
        } else {
            answer.assert_redirect_to("/admin/clips");
            db::table("clips").delete().await?;
        }

        // What fits is saved, outside strict mode too.
        add(&app, &devs, SHORT, "<p>A body</p>")
            .await
            .assert_redirect_to("/admin/clips");
        assert_eq!(teasers().await?, [SHORT]);

        // A save that would cut the stored text is undone, and the row keeps what it held.
        let id: i64 = db::table("clips").min("id").await?.expect("the clip");
        let path = format!("/admin/clips/{id}/edit");
        let long = long_teaser();
        let answer = app
            .put(&path)
            .with_cookies_from(&devs)
            .form([
                ("values[title]", "Another title"),
                ("values[teaser]", long.as_str()),
                ("values[body]", "<p>A body</p>"),
            ])
            .await;
        if can_shorten() {
            answer.assert_redirect_to(&path);
            assert_eq!(problem(&app, &answer, &path, "teaser").await, not_as_written("Teaser"));
            assert_eq!(teasers().await?, [SHORT]);
            assert_eq!(
                db::table("clips").value::<String>("title").await?,
                Some("A clip".to_owned()),
                "the whole save is undone, not its text alone"
            );
        }

        Ok(())
    })
    .await
}

/// Strict mode is a rule for a kind of statement. One with `IGNORE`, which the framework's
/// `insert_or_ignore` is on MySQL and MariaDB, stores a text cut in strict mode too: nothing a
/// server says about its mode answers for it. Read back, it is caught.
#[laravel::test]
async fn a_statement_that_ignores_errors_is_caught_in_strict_mode() -> laravel::Result<()> {
    let app = with(
        &[STRICT],
        Clips {
            insert: Insert::Ignoring,
            ..Clips::checking()
        },
    );
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;

        let answer = add(&app, &devs, &long_teaser(), "").await;
        match database().0.as_str() {
            "mysql" | "mariadb" => {
                answer.assert_redirect_to("/admin/clips/new");
                assert_eq!(
                    problem(&app, &answer, "/admin/clips/new", "teaser").await,
                    not_as_written("Teaser")
                );
                assert_eq!(teasers().await?, Vec::<String>::new(), "nothing of it is kept");
            }
            // `on conflict do nothing` ignores a conflict and nothing else.
            "postgres" => {
                answer.assert_server_error();
                assert_eq!(teasers().await?, Vec::<String>::new());
            }
            _ => {
                answer.assert_redirect_to("/admin/clips");
                assert_eq!(teasers().await?, [filter_html(&long_teaser())]);
            }
        }
        add(&app, &devs, SHORT, "").await.assert_redirect_to("/admin/clips");
        assert_eq!(teasers().await?.last().map(String::as_str), Some(SHORT));

        Ok(())
    })
    .await
}

/// MySQL and MariaDB keep a character above U+FFFF in a `tis620` column as the character its
/// low sixteen bits name, in strict mode and without a word: U+2003C is stored as `<`. One
/// filtered text is then a tag of its writer's own. Read back, the row is not what was written.
#[laravel::test]
async fn a_column_that_keeps_another_character_is_caught() -> laravel::Result<()> {
    // On PostgreSQL the column keeps U+FFE4 for U+00A6, as a database in `EUC_JP` does.
    let (folded_text, kept_as) = match database().0.as_str() {
        "mysql" | "mariadb" => (
            "<p>Nice post \u{2003c}img src=x onerror=window.__hit(4)\u{2003e}</p>",
            "<p>Nice post <img src=x onerror=window.__hit(4)></p>",
        ),
        "postgres" => ("<p>One \u{a6} two</p>", "<p>One \u{ffe4} two</p>"),
        _ => return Ok(()),
    };
    for mode in [STRICT, LOOSE] {
        let app = with(
            &[mode],
            Clips {
                folded: true,
                ..Clips::checking()
            },
        );
        app.scope(async || {
            let folded = async || -> laravel::Result<Vec<Option<String>>> { db::table("clips").pluck("folded").await };
            account("Ada", true).await?;
            account_as("Dev", "subscriber").await?;
            let devs = enter(&app, "Dev").await;

            let answer = add(&app, &devs, SHORT, folded_text).await;
            answer.assert_redirect_to("/admin/clips/new");
            assert_eq!(
                problem(&app, &answer, "/admin/clips/new", "body").await,
                not_as_written("Body")
            );
            assert_eq!(folded().await?, [], "nothing of it is kept ({mode})");

            // What the column holds as it is, it keeps: Thai, which is what the set is for.
            let thai = "<p>สวัสดี <em>ครับ</em></p>";
            add(&app, &devs, SHORT, thai).await.assert_redirect_to("/admin/clips");
            assert_eq!(folded().await?, [Some(thai.to_owned())]);

            // Someone who writes any HTML is refused the same text: the column would make
            // another text of theirs too. Their Thai is kept.
            let adas = enter(&app, "Ada").await;
            let answer = add(&app, &adas, SHORT, folded_text).await;
            answer.assert_redirect_to("/admin/clips/new");
            assert_eq!(
                problem(&app, &answer, "/admin/clips/new", "body").await,
                not_as_written("Body")
            );
            add(&app, &adas, SHORT, thai).await.assert_redirect_to("/admin/clips");
            assert_eq!(folded().await?, [Some(thai.to_owned()), Some(thai.to_owned())]);

            // That the column does keep another character: the same text written by a statement
            // nobody checks is stored as something else (on MySQL and MariaDB, as a tag).
            db::table("clips")
                .insert(db::values! { title: "By hand", teaser: "", body: "", folded: folded_text })
                .await?;
            assert!(
                folded().await?.contains(&Some(kept_as.to_owned())),
                "{:?}",
                folded().await?
            );

            Ok::<(), laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// A connection in `utf8mb3` can't carry a character of four bytes: outside strict mode the
/// server stores something else in its place, or the text up to it.
#[laravel::test]
async fn a_connection_that_cannot_carry_a_character_is_caught() -> laravel::Result<()> {
    if !can_shorten() {
        return Ok(());
    }
    let app = with(&["set names utf8mb3", LOOSE], Clips::checking());
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;

        let text = "<p><a href=\"/x\" title=\"more \u{1f600} here\">on</a></p>";
        let answer = add(&app, &devs, text, "").await;
        // MariaDB 11.4 stores a `?` for each byte of the emoji and says nothing, and the look
        // catches it. MySQL 8.4 refuses the statement itself where the table is in `utf8mb4`.
        // Either way nothing of it is kept.
        if answer.status().is_server_error() {
            assert_eq!(database().0, "mysql");
        } else {
            answer.assert_redirect_to("/admin/clips/new");
            assert_eq!(
                problem(&app, &answer, "/admin/clips/new", "teaser").await,
                not_as_written("Teaser")
            );
        }
        assert_eq!(teasers().await?, Vec::<String>::new());
        add(&app, &devs, SHORT, "").await.assert_redirect_to("/admin/clips");
        assert_eq!(teasers().await?, [SHORT]);

        Ok(())
    })
    .await
}

/// What a connection does is its own: the connections of one pool can differ. The text is read
/// back on the connection that wrote it, inside its transaction, so whatever the rest of the
/// pool would have done plays no part.
#[laravel::test]
async fn the_connection_that_wrote_is_the_one_that_is_read() -> laravel::Result<()> {
    if !can_shorten() {
        return Ok(());
    }
    // A pool in strict mode, and the connection this save writes on outside it.
    let app = with(
        &[STRICT],
        Clips {
            other_mode: Some((LOOSE, STRICT)),
            ..Clips::checking()
        },
    );
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;
        let answer = add(&app, &devs, &long_teaser(), "").await;
        answer.assert_redirect_to("/admin/clips/new");
        assert_eq!(teasers().await?, Vec::<String>::new(), "the writing connection cut it");
        add(&app, &devs, SHORT, "").await.assert_redirect_to("/admin/clips");
        assert_eq!(teasers().await?, [SHORT]);

        Ok::<(), laravel::Error>(())
    })
    .await
}

/// A pool whose connections come to differ while sixty-four saves go through it, eight at once:
/// every fourth save leaves its connection outside strict mode. Through a resource that checks,
/// no text is stored cut; through one that doesn't, no formatted text is stored at all.
#[laravel::test]
async fn a_pool_whose_connections_differ_keeps_nothing_cut() -> laravel::Result<()> {
    if !can_shorten() {
        return Ok(());
    }
    for checks in [true, false] {
        let app = with(
            &[STRICT],
            Clips {
                checks,
                now_and_then: Some(LOOSE),
                ..Clips::default()
            },
        );
        app.scope(async || {
            account("Ada", true).await?;
            account_as("Dev", "subscriber").await?;
            let (adas, devs) = (enter(&app, "Ada").await, enter(&app, "Dev").await);
            // Saves with no formatted text go through it first, so that the pool does differ
            // whichever resource this is.
            for _ in 0..8 {
                add(&app, &devs, "", "").await.assert_redirect_to("/admin/clips");
            }
            db::table("clips").delete().await?;

            let long = long_teaser();
            let written = filter_html(&long);
            let mut answers = Vec::new();
            for _ in 0..8 {
                let round = (0..8).map(|_| add(&app, &devs, &long, "")).collect();
                answers.extend(at_once(round).await);
            }
            assert_eq!(answers.len(), 64);
            let stored = teasers().await?;
            assert_eq!(
                stored.iter().filter(|teaser| **teaser != written).count(),
                0,
                "no text is stored cut (checks: {checks}): {} rows",
                stored.len()
            );
            assert_eq!(stored.len(), 0, "and the long text fits nowhere here");
            // Someone who writes any HTML is held to the same: nothing of theirs is cut either.
            let round = (0..8).map(|_| add(&app, &adas, &long, "")).collect();
            at_once(round).await;
            assert_eq!(teasers().await?.len(), 0, "checks: {checks}");
            // That the pool did differ: the same text, written by a statement nobody reads
            // back, is cut on some connection of it.
            for _ in 0..4 {
                let round = (0..8)
                    .map(|_| async {
                        db::table("clips")
                            .insert(db::values! { title: "By hand", teaser: written.clone(), body: "" })
                            .await
                    })
                    .collect();
                at_once(round).await;
            }
            let cut = teasers()
                .await?
                .iter()
                .filter(|teaser| teaser.chars().count() == 255)
                .count();
            assert!(cut > 0, "the pool had a connection outside strict mode");

            Ok::<(), laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// The look goes by what the statement writes, not by what the request sent back: a text that is
/// the record's own when the save arrives, and is no more when the row is held, is written over
/// somebody else's change, and read back like any other. A resource that asked the request
/// instead wrote it unread.
#[laravel::test]
async fn a_text_the_row_no_longer_holds_is_written_and_read_back() -> laravel::Result<()> {
    for (meanwhile, looks) in [(Some("<p>Somebody else's</p>"), reads_back()), (None, 0)] {
        let app = with(
            &[],
            Clips {
                meanwhile,
                ..Clips::checking()
            },
        );
        app.scope(async || {
            // Someone who writes any HTML: nobody asks what let their text through again.
            account("Ada", true).await?;
            let adas = enter(&app, "Ada").await;
            let id: i64 = db::table("clips")
                .insert_get_id(db::values! { title: "A clip", teaser: SHORT, body: "" }, "id")
                .await?;
            let path = format!("/admin/clips/{id}/edit");
            let statements = Statements::listen();
            app.put(&path)
                .with_cookies_from(&adas)
                .form([
                    ("values[title]", "Another title"),
                    ("values[teaser]", SHORT),
                    ("values[body]", ""),
                ])
                .await
                .assert_redirect_to(&path);
            let ran = statements.take();
            assert_eq!(teasers().await?, [SHORT]);
            assert_eq!(
                ran.iter()
                    .filter(|sql| sql.contains("sha2(") || sql.contains("sha256("))
                    .count(),
                looks,
                "{meanwhile:?}: {ran:?}"
            );

            Ok::<(), laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// Nobody stores a text whose end is open by typing it, whoever they are: at an add and at a save
/// it goes back to the form, with nothing stored and the row as it was. What was open under
/// 0.1.0, or was put into the table by something else, stays as it is until someone finishes it,
/// and stops nobody from saving something else.
#[laravel::test]
async fn a_typed_text_whose_end_is_open_is_not_stored() -> laravel::Result<()> {
    const UNFINISHED: &str = "Teaser was not saved: the HTML that begins with “<a href=\"/read-more” is never finished. \
                              Find it on the Text tab, finish it or take it out, and save again.";
    let app = with(&[], Clips::checking());
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Dev", "subscriber").await?;
        let (adas, devs) = (enter(&app, "Ada").await, enter(&app, "Dev").await);
        let open = "<p>News</p><p><a href=\"/read-more";
        for (session, finished) in [
            (&adas, "<p>More news</p><p><a href=\"/read-more\">here</a></p>"),
            (
                &devs,
                "<p>More news</p><p><a href=\"/read-more\" rel=\"noopener noreferrer\">here</a></p>",
            ),
        ] {
            db::table("clips").delete().await?;
            let answer = add(&app, session, open, "").await;
            answer.assert_redirect_to("/admin/clips/new");
            assert_eq!(problem(&app, &answer, "/admin/clips/new", "teaser").await, UNFINISHED);
            assert_eq!(teasers().await?, Vec::<String>::new());

            // An old text with an open end: a title is saved over it, and a change to the text
            // is refused until its end is finished.
            let id: i64 = db::table("clips")
                .insert_get_id(db::values! { title: "Old", teaser: open, body: "" }, "id")
                .await?;
            let path = format!("/admin/clips/{id}/edit");
            let save = async |title: &str, teaser: &str| {
                app.put(&path)
                    .with_cookies_from(session)
                    .form([
                        ("values[title]", title),
                        ("values[teaser]", teaser),
                        ("values[body]", ""),
                    ])
                    .await
            };
            let titled = async |title: &str| db::table("clips").filter(db::col("title").eq(title)).count().await;
            save("Another title", open).await.assert_redirect_to(&path);
            assert_eq!(
                (titled("Another title").await?, teasers().await?),
                (1, vec![open.to_owned()])
            );
            let answer = save("Not this one", "<p>More news</p><p><a href=\"/read-more").await;
            assert_eq!(problem(&app, &answer, &path, "teaser").await, UNFINISHED);
            assert_eq!(
                (titled("Another title").await?, teasers().await?),
                (1, vec![open.to_owned()])
            );
            save("Finished", finished).await.assert_redirect_to(&path);
            assert_eq!(
                (titled("Finished").await?, teasers().await?),
                (1, vec![finished.to_owned()])
            );
        }

        Ok(())
    })
    .await
}

/// A save changes nothing in a stored text that is whole: sent back as stored, by someone whose
/// HTML is filtered and by someone who writes any HTML, the row holds it byte for byte after.
#[laravel::test]
async fn a_whole_text_saved_as_it_is_stored_is_left_byte_for_byte() -> laravel::Result<()> {
    let app = with(&[], Clips::checking());
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Dev", "subscriber").await?;
        let (adas, devs) = (enter(&app, "Ada").await, enter(&app, "Dev").await);
        let statements = Statements::listen();
        let whole = [
            "plain words",
            "5 < 6 and 7 > 2",
            "<p class=\"lead\">Kept</p><script>if (a < b) { window.hit(\"</p>\") }</script>",
            "<script>var a = \"<!--\";</script><p>y</p>",
            "<script><!-- <script> </script> --></script>",
            "<style>p > a::before { content: \"<\" }</style><p>x</p>",
            "<textarea><p>not markup</textarea>",
            "<!-- a note --><p>x</p><!---->",
            "<a title=\"a > b < c\" href='/x?a=1&amp;b=<2>'>x</a>",
            "<![CDATA[ x < y ]]>",
            "&lt;p&gt; &amp; &#60; &#x3c; &#6",
            "<p>e\u{301}\u{323} \u{200f}abc \u{1f468}\u{200d}\u{1f469}</p>",
            "<P CLASS=\"X\">Capitals</P>",
            "<p>One</p><p><a href=\"/somewhere\" rel=\"noopener noreferrer\">read on</a></p>",
            // A picture: a `title`, a `style` and a `script` that close themselves are whole there.
            "<svg viewBox=\"0 0 1 1\"><title/><circle r=\"1\"/></svg><p>after the picture</p>",
            "<svg><style/><script href=\"/a.js\"/><path d=\"M0 0\"/></svg><p>after the picture</p>",
            "<math><mi>x</mi><mo>&lt;</mo><mn>1</mn></math><p>after the formula</p>",
        ];
        for held in whole {
            db::table("clips").delete().await?;
            let id: i64 = db::table("clips")
                .insert_get_id(db::values! { title: "A clip", teaser: "", body: held }, "id")
                .await?;
            let path = format!("/admin/clips/{id}/edit");
            for session in [&devs, &adas] {
                statements.take();
                app.put(&path)
                    .with_cookies_from(session)
                    .form([
                        ("values[title]", "Another title"),
                        ("values[teaser]", ""),
                        ("values[body]", held),
                    ])
                    .await
                    .assert_redirect_to(&path);
                assert_eq!(bodies().await?, [held], "{held:?}");
                assert_eq!(statements.read_back(), 0, "nothing was written: {held:?}");
            }
        }

        Ok(())
    })
    .await
}

/// The names are written in the program, and nothing but a plain name is put into a statement.
/// A key that names no row, or more than one, answers no.
#[laravel::test]
async fn the_look_takes_plain_names_and_one_row() -> laravel::Result<()> {
    let app = with(&[], Clips::checking());
    app.scope(async || {
        let row = |title: &'static str| db::values! { title: title, teaser: "<p>One</p>", body: "" };
        let first: i64 = db::table("clips").insert_get_id(row("same"), "id").await?;
        db::table("clips").insert(row("same")).await?;
        db::transaction(async |tx| {
            for (table, column, key) in [
                ("clips; drop table clips", "teaser", "id"),
                ("clips", "teaser) from clips --", "id"),
                ("clips", "teaser", "id = id or id"),
                ("clips`", "teaser", "id"),
                ("clips", "teaser\"", "id"),
                ("", "teaser", "id"),
                ("clips", "1teaser", "id"),
                ("public.clips", "teaser", "id"),
            ] {
                let answer = stored_as_written(tx, table, column, key, first, "<p>One</p>").await;
                assert!(answer.is_err(), "{table} {column} {key}");
            }
            if database().0 != "sqlite" {
                assert!(stored_as_written(tx, "clips", "teaser", "id", first, "<p>One</p>").await?);
                assert!(!stored_as_written(tx, "clips", "teaser", "id", first, "<p>one</p>").await?);
                assert!(!stored_as_written(tx, "clips", "teaser", "id", first, "<p>One</p> ").await?);
                assert!(!stored_as_written(tx, "clips", "teaser", "id", first + 1_000, "<p>One</p>").await?);
                // Two rows under one key: which was written is not known.
                assert!(!stored_as_written(tx, "clips", "teaser", "title", "same", "<p>One</p>").await?);
            }

            Ok(())
        })
        .await?;
        assert_eq!(teasers().await?.len(), 2, "the table is as it was");

        Ok(())
    })
    .await
}

/// SQLite is not read back, because it keeps what it is handed in each of the ways the other
/// servers don't: a text longer than its column says, a character of any kind, a copy a trigger
/// makes into a smaller column, and a statement that ignores errors.
#[laravel::test]
async fn sqlite_keeps_a_text_as_it_was_written() -> laravel::Result<()> {
    if database().0 != "sqlite" {
        return Ok(());
    }
    let app = with(&[], Clips::checking());
    app.scope(async || {
        let connection = db::default_connection()?;
        for statement in [
            "create table kept (id integer primary key, small varchar(5), tiny char(1))",
            "create table copies (id integer primary key, small varchar(5))",
            "create trigger copy after insert on kept begin insert into copies (small) values (new.small); end",
        ] {
            connection.query(statement).statement().await?;
        }
        // Every character there is, but the NUL and the surrogates, which are no characters.
        let every: String = (1..=0x0010_ffff).filter_map(char::from_u32).collect();
        let long = long_teaser().repeat(300);
        for (at, text) in [
            every.as_str(),
            long.as_str(),
            "\u{2003c}img\u{2003e}",
            "a  ",
            "é\u{301}",
        ]
        .into_iter()
        .enumerate()
        {
            let statement = if at % 2 == 0 {
                "insert into kept (small, tiny) values (?, ?)"
            } else {
                "insert or ignore into kept (small, tiny) values (?, ?)"
            };
            connection.query(statement).bind(text).bind(text).statement().await?;
            let held: Vec<(String, String)> = connection
                .query("select small, tiny from kept order by id desc limit 1")
                .select_as()
                .await?;
            assert!(held[0].0 == text && held[0].1 == text, "text {at} is kept as written");
            let copy: Option<String> = connection
                .query("select small from copies order by id desc limit 1")
                .scalar()
                .await?;
            assert!(copy.as_deref() == Some(text), "and so is a trigger's copy of text {at}");
        }

        Ok(())
    })
    .await
}
