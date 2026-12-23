//! A formatted text from someone whose HTML is filtered is safe only as the filter wrote it. A
//! database can store something else: MySQL and MariaDB cut a text that doesn't fit its column
//! or its character set, outside strict mode and, for some statements, in it; a column in some
//! character sets keeps another character in place of one it can't hold. So such a text is read
//! back where it was written (`stored_as_written`), and a resource that doesn't do that is not
//! handed one at all, on any database.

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
    Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Values, filter_html, filtered,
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
}

impl Clips {
    fn checking() -> Self {
        Self {
            checks: true,
            ..Self::default()
        }
    }

    /// Writes a clip and, where the resource checks, reads each filtered text back.
    async fn write(&self, request: &Request, id: Option<i64>, values: &Values) -> laravel::Result<i64> {
        let nth = {
            let mut saves = self.saves.lock().unwrap_or_else(PoisonError::into_inner);
            *saves += 1;
            *saves
        };
        let (checks, insert, other_mode, now_and_then) = (self.checks, self.insert, self.other_mode, self.now_and_then);
        let body_in = if self.folded { "folded" } else { "body" };
        db::transaction(async |tx| {
            if let Some((set, _)) = other_mode {
                tx.query(set).statement().await?;
            }
            if let Some(set) = now_and_then.filter(|_| nth % 4 == 0) {
                tx.query(set).statement().await?;
            }
            let row = if body_in == "folded" {
                db::values! {
                    title: values["title"].clone(),
                    teaser: values["teaser"].clone(),
                    body: "",
                    folded: values["body"].clone(),
                }
            } else {
                db::values! {
                    title: values["title"].clone(),
                    teaser: values["teaser"].clone(),
                    body: values["body"].clone(),
                }
            };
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
            // What the README tells a resource that stores a formatted text.
            let mut not_kept = None;
            for (key, column, label) in [("teaser", "teaser", "Teaser"), ("body", body_in, "Body")] {
                if checks
                    && not_kept.is_none()
                    && filtered(request, key)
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
        "clips"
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

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        Ok(Ok(self.write(request, None, values).await?.to_string()))
    }

    async fn update(
        &self,
        request: &Request,
        id: &str,
        values: &Values,
    ) -> laravel::Result<Option<Result<(), Invalid>>> {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(None);
        };
        self.write(request, Some(id), values).await?;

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
                         isn't safe to show. The site's developer has to add that check.";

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

/// The rule asks nothing of any server: a resource that doesn't read back what it wrote is
/// handed no filtered text, whatever the database.
#[laravel::test]
async fn a_filtered_text_is_refused_where_nothing_checks_what_was_stored() -> laravel::Result<()> {
    keep_the_log();
    let app = with(&[], Clips::default());
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Dev", "subscriber").await?;
        let (adas, devs) = (enter(&app, "Ada").await, enter(&app, "Dev").await);
        let statements = Statements::listen();
        logged("");

        // Someone whose HTML is filtered: a long text, and a short one that would fit anywhere.
        for teaser in [long_teaser(), SHORT.to_owned()] {
            statements.take();
            let answer = add(&app, &devs, &teaser, "").await;
            answer.assert_redirect_to("/admin/clips/new");
            let ran = statements.take();
            // The signed-in person and their grants, as for any save: the refusal asks nothing.
            assert_eq!(ran.len(), 2, "{ran:?}");
            assert_eq!(problem(&app, &answer, "/admin/clips/new", "teaser").await, UNCHECKED);
        }
        assert_eq!(teasers().await?, Vec::<String>::new(), "nothing is stored");
        // The developer is told what to add, once, however many saves met it.
        let said = logged("doesn't check what its database stored");
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains("stored_as_written") && said[0].contains("checks_what_it_stored"),
            "{said:?}"
        );

        // Someone who writes any HTML is not held to it: what they write is theirs.
        add(&app, &adas, "<p>An administrator's</p>", "")
            .await
            .assert_redirect_to("/admin/clips");
        assert_eq!(teasers().await?, ["<p>An administrator's</p>"]);
        // Nor is a form with no formatted text in it,
        add(&app, &devs, "", "").await.assert_redirect_to("/admin/clips");
        // nor a text sent back as the record holds it.
        let id: i64 = db::table("clips").min("id").await?.expect("the clip");
        let path = format!("/admin/clips/{id}/edit");
        let save = |teaser: &'static str| {
            app.put(&path).with_cookies_from(&devs).form([
                ("values[title]", "Another title"),
                ("values[teaser]", teaser),
                ("values[body]", ""),
            ])
        };
        save("<p>An administrator's</p>").await.assert_redirect_to(&path);
        assert_eq!(
            db::table("clips")
                .filter(db::col("id").eq(id))
                .value::<String>("title")
                .await?,
            Some("Another title".to_owned())
        );
        // Changed by someone whose HTML is filtered, it is a filtered text, and refused.
        let answer = save("<p>Changed</p>").await;
        answer.assert_redirect_to(&path);
        assert_eq!(problem(&app, &answer, &path, "teaser").await, UNCHECKED);
        assert_eq!(teasers().await?[0], "<p>An administrator's</p>");

        Ok(())
    })
    .await
}

#[laravel::test]
async fn a_resource_that_checks_reads_back_each_filtered_text_it_wrote() -> laravel::Result<()> {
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

        // What nobody filtered is not read back: someone who writes any HTML, and no text at all.
        add(&app, &adas, "<p>An administrator's</p>", "")
            .await
            .assert_redirect_to("/admin/clips");
        add(&app, &devs, "", "").await.assert_redirect_to("/admin/clips");
        assert_eq!(statements.read_back(), 0);

        // Sent back as it is stored, a text is no new text; changed, it is read back again.
        let id: i64 = db::table("clips").min("id").await?.expect("the clip");
        let path = format!("/admin/clips/{id}/edit");
        let save = |teaser: &'static str| {
            app.put(&path).with_cookies_from(&devs).form([
                ("values[title]", "Another title"),
                ("values[teaser]", teaser),
                ("values[body]", ""),
            ])
        };
        statements.take();
        save(SHORT).await.assert_redirect_to(&path);
        assert_eq!(statements.read_back(), 0, "a text kept as stored is not read back");
        save("<p>Changed</p>").await.assert_redirect_to(&path);
        assert_eq!(statements.read_back(), reads_back());
        assert_eq!(teasers().await?[0], "<p>Changed</p>");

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

            // That the column does keep another character: the same text from someone nobody
            // checks is stored as something else (on MySQL and MariaDB, as a tag).
            let adas = enter(&app, "Ada").await;
            add(&app, &adas, SHORT, folded_text)
                .await
                .assert_redirect_to("/admin/clips");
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
/// server stores the text up to it.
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
        // MariaDB 11.4 stores the text up to the emoji, and the look catches it. MySQL 8.4 refuses
        // the statement itself where the table is in `utf8mb4` (it stores it cut where the
        // database is in `utf8mb3` too). Either way nothing of it is kept.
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
/// no text is stored cut; through one that doesn't, no filtered text is stored at all.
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
            // Someone who writes any HTML saves through it first, so that the pool does differ
            // whichever resource this is.
            for _ in 0..8 {
                add(&app, &adas, "<p>An administrator's</p>", "").await;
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
            // That the pool did differ: the same save, by someone nobody checks, is cut on some
            // connection of it.
            let mut cut = 0;
            for _ in 0..16 {
                add(&app, &adas, &long, "").await;
            }
            for teaser in teasers().await? {
                cut += usize::from(teaser.chars().count() == 255);
            }
            assert!(cut > 0, "the pool had a connection outside strict mode");

            Ok::<(), laravel::Error>(())
        })
        .await?;
    }

    Ok(())
}

/// A text that was cut before anything checked is still in its table. Saved by someone whose
/// HTML is filtered, sent back exactly as it is stored, it is judged again and mended: the tag
/// the cut left open is left out, and the next text has nothing to finish.
#[laravel::test]
async fn a_text_that_was_stored_cut_is_mended_when_it_is_saved() -> laravel::Result<()> {
    let app = with(&[], Clips::checking());
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;
        // As a server outside strict mode left it under 0.1.0: the first 255 characters.
        let cut: String = filter_html(&long_teaser()).chars().take(255).collect();
        assert!(otwdesign_admin::ends_inside_a_tag(&cut));
        let id: i64 = db::table("clips")
            .insert_get_id(db::values! { title: "A clip", teaser: cut.clone(), body: "" }, "id")
            .await?;
        let path = format!("/admin/clips/{id}/edit");
        app.put(&path)
            .with_cookies_from(&devs)
            .form([
                ("values[title]", "Another title"),
                ("values[teaser]", cut.as_str()),
                ("values[body]", ""),
            ])
            .await
            .assert_redirect_to(&path);
        let mended = teasers().await?.remove(0);
        assert_eq!(mended, format!("<p>{}</p><p></p>", "a".repeat(180)));
        // The same person's next text, the one that finished the tag under 0.1.0.
        let next = "<p>\" onmouseover=\"window.__hit(8)\" style=\"position:fixed;inset:0\" x=</p>";
        add(&app, &devs, next, "").await.assert_redirect_to("/admin/clips");
        let page = teasers().await?.concat();
        assert!(!otwdesign_admin::ends_inside_a_tag(&teasers().await?[0]));
        assert!(page.contains("</p><p>\" onmouseover=\"window.__hit(8)\""), "{page}");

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
