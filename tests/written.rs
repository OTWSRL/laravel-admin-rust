//! A formatted text from someone whose HTML is filtered is safe only whole. MySQL and MariaDB
//! outside strict mode shorten a text that doesn't fit its column or its connection's character
//! set, and a text cut inside a tag is finished by the same person's next text. So such a text
//! is not saved on a connection that would shorten it.

mod common;

use std::sync::{Arc, Mutex, PoisonError};

use common::*;
use laravel::config::database::Database;
use laravel::db::{self, SqlSafeStr};
use laravel::prelude::Request;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use otwdesign_admin::{
    Action, Column, Field, Invalid, ListQuery, Listing, RegistersAdmin, Resource, Values, filtered, stores_text_whole,
};
use serde_json::Value;

/// Clips, kept in a table: a title, a teaser in a `varchar(255)` and a body in a `TEXT`.
#[derive(Clone, Default)]
struct Clips {
    /// Whether the resource asks the connection it writes on, as a package that writes in a
    /// transaction does. Left out, the admin asks for it.
    asks: bool,
    /// The statement that puts the connection this resource writes on into another mode than
    /// the rest of the pool has, and the one that puts it back: a pool whose connections differ.
    other_mode: Option<(&'static str, &'static str)>,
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

    fn asks_its_own_connection(&self) -> bool {
        self.asks
    }

    async fn create(&self, request: &Request, values: &Values) -> laravel::Result<Result<String, Invalid>> {
        let insert = async |values: &Values| {
            db::table("clips")
                .insert_get_id(
                    db::values! {
                        title: values["title"].clone(),
                        teaser: values["teaser"].clone(),
                        body: values["body"].clone(),
                    },
                    "id",
                )
                .await
        };
        if !self.asks && self.other_mode.is_none() {
            return Ok(Ok(insert(values).await?.to_string()));
        }
        // What the README tells a resource that writes in a transaction.
        let carries = filtered(request, "teaser") || filtered(request, "body");
        let (asks, other_mode) = (self.asks, self.other_mode);
        db::transaction(async |tx| {
            if let Some((set, _)) = other_mode {
                tx.query(set).statement().await?;
            }
            let outcome = if asks && carries && !stores_text_whole(tx).await? {
                Ok(Err(Invalid::shortened("teaser", "Teaser")))
            } else {
                insert(values).await.map(|id| Ok(id.to_string()))
            };
            // The connection goes back to its pool as it came.
            if let Some((_, back)) = other_mode {
                tx.query(back).statement().await?;
            }

            outcome
        })
        .await
    }

    async fn update(&self, _: &Request, id: &str, values: &Values) -> laravel::Result<Option<Result<(), Invalid>>> {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(None);
        };
        db::table("clips")
            .filter(db::col("id").eq(id))
            .update(db::values! {
                title: values["title"].clone(),
                teaser: values["teaser"].clone(),
                body: values["body"].clone(),
            })
            .await?;

        Ok(Some(Ok(())))
    }
}

/// Whether the tests run on a server that can shorten a text: MySQL or MariaDB.
fn can_shorten() -> bool {
    matches!(database().0.as_str(), "mysql" | "mariadb")
}

/// An application with the clips. `loose` puts every connection of its pool outside strict mode,
/// as a server whose owner switched strict mode off hands them out.
fn with_clips(loose: bool) -> Application {
    with(loose, Clips::default())
}

fn with(loose: bool, clips: Clips) -> Application {
    bare()
        .with_config(move |config, _| {
            for connection in config.section_mut::<Database>().connections.values_mut() {
                if loose && can_shorten() {
                    connection.init_sql.push(LOOSE.into_sql_str());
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

const SHORTENED: &str = "Teaser can't be saved as formatted text on this site yet: its database shortens a text that \
                         doesn't fit, and formatted text that is cut short isn't safe to show. The site's owner has to \
                         switch the database's strict mode on.";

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

    /// How many of the statements since the last look asked for the connection's mode.
    fn asked_the_mode(&self) -> usize {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
            .iter()
            .filter(|sql| sql.to_lowercase().contains("sql_mode"))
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

#[laravel::test]
async fn a_filtered_text_is_not_saved_where_the_database_would_shorten_it() -> laravel::Result<()> {
    let app = with_clips(true);
    app.scope(async || {
        account("Ada", true).await?;
        account_as("Dev", "subscriber").await?;
        let (adas, devs) = (enter(&app, "Ada").await, enter(&app, "Dev").await);
        let statements = Statements::listen();

        // Someone whose HTML is filtered, a text longer than its column.
        statements.asked_the_mode();
        let answer = add(&app, &devs, &long_teaser(), "").await;
        if can_shorten() {
            let stored: Vec<usize> = teasers().await?.iter().map(|teaser| teaser.chars().count()).collect();
            assert_eq!(
                stored,
                Vec::<usize>::new(),
                "nothing of a text that would be cut is stored"
            );
            answer.assert_redirect_to("/admin/clips/new");
            assert_eq!(
                statements.asked_the_mode(),
                1,
                "the connection is asked once at that save"
            );
            assert_eq!(problem(&app, &answer, "/admin/clips/new", "teaser").await, SHORTENED);
        } else {
            assert_eq!(statements.asked_the_mode(), 0, "only MySQL and MariaDB are asked");
        }

        // A short one would fit, and is refused all the same there: what fits is the column's
        // to say and the connection's character set's, and the admin knows neither.
        let answer = add(&app, &devs, "<p>Short <em>and</em> sweet</p>", "").await;
        if can_shorten() {
            answer.assert_redirect_to("/admin/clips/new");
            assert_eq!(teasers().await?, Vec::<String>::new());
        } else {
            answer.assert_redirect_to("/admin/clips");
        }

        // Someone who writes any HTML is not asked about: what they write is theirs.
        statements.asked_the_mode();
        add(&app, &adas, "<p>An administrator's</p>", "")
            .await
            .assert_redirect_to("/admin/clips");
        assert_eq!(statements.asked_the_mode(), 0, "a text nobody filtered asks nothing");
        assert!(teasers().await?.contains(&"<p>An administrator's</p>".to_owned()));

        // A form with no formatted text in it asks nothing either.
        add(&app, &devs, "", "").await.assert_redirect_to("/admin/clips");
        assert_eq!(
            statements.asked_the_mode(),
            0,
            "a save without formatted text asks nothing"
        );

        Ok(())
    })
    .await
}

/// In strict mode, which both servers start in, a text that fits is saved and one that doesn't
/// is the server's own refusal: nothing is stored either way that isn't whole.
#[laravel::test]
async fn in_strict_mode_a_filtered_text_is_saved_and_the_connection_asked_once() -> laravel::Result<()> {
    let app = with_clips(false);
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;
        let statements = Statements::listen();

        statements.asked_the_mode();
        add(&app, &devs, "<p>Short <em>and</em> sweet</p>", "<p>A body</p>")
            .await
            .assert_redirect_to("/admin/clips");
        assert_eq!(teasers().await?, ["<p>Short <em>and</em> sweet</p>"]);
        // One statement for the save, however many of its texts were filtered.
        assert_eq!(statements.asked_the_mode(), usize::from(can_shorten()));

        // Sent back as it is stored, a text is no new text: nothing is asked.
        let id: i64 = db::table("clips").value("id").await?.expect("the clip");
        let path = format!("/admin/clips/{id}/edit");
        let save = |title: &'static str, teaser: &'static str| {
            app.put(&path).with_cookies_from(&devs).form([
                ("values[title]", title),
                ("values[teaser]", teaser),
                ("values[body]", "<p>A body</p>"),
            ])
        };
        statements.asked_the_mode();
        save("Another title", "<p>Short <em>and</em> sweet</p>")
            .await
            .assert_redirect_to(&path);
        assert_eq!(statements.asked_the_mode(), 0, "a text kept as stored asks nothing");
        // Changed, it is filtered again, and asked about again.
        save("Another title", "<p>Changed</p>").await.assert_redirect_to(&path);
        assert_eq!(statements.asked_the_mode(), usize::from(can_shorten()));
        assert_eq!(teasers().await?, ["<p>Changed</p>"]);

        if can_shorten() {
            // What doesn't fit is the server's own error in strict mode, and nothing is stored.
            add(&app, &devs, &long_teaser(), "").await.assert_server_error();
            assert_eq!(teasers().await?.len(), 1);
        }

        Ok(())
    })
    .await
}

/// The mode is a connection's. A resource that writes in a transaction asks the connection that
/// transaction is on, and is right whatever the rest of the pool is in.
#[laravel::test]
async fn the_connection_that_writes_is_the_one_that_answers() -> laravel::Result<()> {
    if !can_shorten() {
        return Ok(());
    }
    // A pool in strict mode, and the connection this save writes on outside it.
    let app = with(
        false,
        Clips {
            asks: true,
            other_mode: Some((LOOSE, STRICT)),
        },
    );
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;
        let statements = Statements::listen();
        statements.asked_the_mode();
        let answer = add(&app, &devs, &long_teaser(), "").await;
        assert_eq!(
            teasers().await?,
            Vec::<String>::new(),
            "the writing connection would have cut it"
        );
        answer.assert_redirect_to("/admin/clips/new");
        assert_eq!(problem(&app, &answer, "/admin/clips/new", "teaser").await, SHORTENED);

        Ok::<(), laravel::Error>(())
    })
    .await?;

    // A pool outside strict mode, and the connection this save writes on in it: a text that
    // fits is saved, and the admin asks nothing for a resource that asks itself.
    let app = with(
        true,
        Clips {
            asks: true,
            other_mode: Some((STRICT, LOOSE)),
        },
    );
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;
        let statements = Statements::listen();
        statements.asked_the_mode();
        add(&app, &devs, "<p>Fits</p>", "")
            .await
            .assert_redirect_to("/admin/clips");
        assert_eq!(teasers().await?, ["<p>Fits</p>"]);
        // The resource's two changes of its own connection's mode, and its one look.
        assert_eq!(statements.asked_the_mode(), 3);

        Ok(())
    })
    .await
}

/// Nothing is remembered from one save to the next: a mode that changes while the application
/// runs is the mode the next save meets, in both directions, with no restart.
#[laravel::test]
async fn a_mode_that_changes_while_the_application_runs_is_met_by_the_next_save() -> laravel::Result<()> {
    if !can_shorten() {
        return Ok(());
    }
    // One connection, so that the mode set here is the mode every save finds.
    let app = bare()
        .with_config(|config, _| {
            for connection in config.section_mut::<Database>().connections.values_mut() {
                connection.max_connections = 1;
            }
        })
        .with_services(|app| {
            app.admin().resource(Clips::default());
        })
        .create();
    app.scope(async || {
        account_as("Dev", "subscriber").await?;
        let devs = enter(&app, "Dev").await;
        let set = async |mode: &'static str| db::default_connection()?.query(mode).statement().await;
        let text = "<p>Short <em>and</em> sweet</p>";

        add(&app, &devs, text, "").await.assert_redirect_to("/admin/clips");
        // Each of these leaves out both of the words that make a server refuse what doesn't fit.
        for loose in [
            LOOSE,
            "set session sql_mode = 'ANSI'",
            "set session sql_mode = 'NO_ENGINE_SUBSTITUTION,ONLY_FULL_GROUP_BY'",
        ] {
            set(loose).await?;
            add(&app, &devs, text, "").await.assert_redirect_to("/admin/clips/new");
        }
        assert_eq!(
            teasers().await?.len(),
            1,
            "nothing was saved while the connection would shorten"
        );
        // And each of these has one of them: `TRADITIONAL` is a name for a set that holds both.
        for strict in [
            STRICT,
            "set session sql_mode = 'STRICT_ALL_TABLES'",
            "set session sql_mode = 'TRADITIONAL'",
            "set session sql_mode = 'strict_trans_tables'",
        ] {
            set(strict).await?;
            add(&app, &devs, text, "").await.assert_redirect_to("/admin/clips");
        }
        assert_eq!(teasers().await?.len(), 5, "saves are taken again once the mode is back");

        Ok(())
    })
    .await
}
