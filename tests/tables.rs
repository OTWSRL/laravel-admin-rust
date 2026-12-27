//! Tables that are there before the migration that makes them has run: what a run of `migrate` left that was cut
//! short, on MySQL and MariaDB, or the application's own. Nothing of them is dropped, and what the migration says to
//! do makes it good, run as it is printed: for the admin's own table and for a package's.

mod common;

use common::*;
use laravel::db::{self, AssertSqlSafe, Transaction, col, values};
use laravel::testing::prelude::*;
use otwdesign_admin::begin_again;

const SHELVES: [&str; 2] = ["shelves", "shelf_books"];

/// What a package's migration does: two tables, the second of which points at the first.
async fn shelves(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    begin_again(tx, &SHELVES).await?;
    tx.schema()
        .create("shelves", |table| {
            table.id();
            table.string("name").unique();
        })
        .await?;
    tx.schema()
        .create("shelf_books", |table| {
            table.id();
            table.foreign_id("shelf_id");
            table.foreign(["shelf_id"]).references("shelves", ["id"]);
        })
        .await
}

async fn migrated() -> laravel::Result<()> {
    db::transaction(async |tx| shelves(tx).await).await
}

/// The names that `says` tells of behind `words`, up to the end of that sentence.
fn named<'a>(says: &'a str, words: &str) -> Vec<&'a str> {
    let Some((_, told)) = says.split_once(words) else {
        return Vec::new();
    };
    let told = told.split_once("`.").map_or(told, |(told, _)| told);

    told.split('`').skip(1).step_by(2).collect()
}

/// `name` as the database takes any, a schema before it included.
fn quoted(name: &str) -> String {
    let sign = if ["mysql", "mariadb"].contains(&database().0.as_str()) {
        "`"
    } else {
        "\""
    };
    let parts: Vec<_> = name.split('.').map(|part| format!("{sign}{part}{sign}")).collect();

    parts.join(".")
}

async fn runs(statement: &str) -> laravel::Result<()> {
    db::default_connection()?
        .query(AssertSqlSafe(statement.to_owned()))
        .unprepared()
        .await
        .map(drop)
}

async fn drops(tables: &[&str]) -> laravel::Result<()> {
    for table in tables {
        runs(&format!("DROP TABLE IF EXISTS {}", quoted(table))).await?;
    }

    Ok(())
}

async fn are_there() -> laravel::Result<Vec<&'static str>> {
    db::transaction(async |tx| {
        let mut there = Vec::new();
        for table in SHELVES {
            if tx.schema().has_table(table).await? {
                there.push(table);
            }
        }

        Ok(there)
    })
    .await
}

#[laravel::test]
async fn what_a_migration_finds_is_never_dropped_and_what_it_says_makes_it_good() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_tables").await?;
    let keeps_each_table = ["mysql", "mariadb"].contains(&database().0.as_str());
    app.scope(async || {
        // The admin's own, cut between its table and the note that it was made.
        app.command("migrate --force").await.assert_exit_code(0);
        let noted =
            db::table("migrations").filter(col("migration").eq("2026_12_26_000000_create_admin_password_links"));
        assert_eq!(noted.delete().await?, 1);
        app.command("migrate --force").await.assert_exit_code(1);
        assert_eq!(db::table("admin_password_links").count().await?, 0, "it is there still");
        drops(&["admin_password_links"]).await?;
        app.command("migrate --force").await.assert_exit_code(0);

        // A package's, cut after its first table and after its second, which points at the first.
        for made in [1, 2] {
            drops(&["shelf_books", "shelves"]).await?;
            migrated().await?;
            let left = &SHELVES[..made];
            drops(&SHELVES[made..]).await?;
            let says = migrated().await.expect_err("they are there").to_string();
            assert_eq!(are_there().await?, left, "nothing is dropped");
            assert!(says.contains(&format!("({})", left.join(", "))), "{says}");
            assert_eq!(says.contains("cut short"), keeps_each_table, "{says}");
            if keeps_each_table {
                for table in named(&says, "drop them, in this order: ") {
                    runs(&format!("DROP TABLE {}", quoted(table))).await?;
                }
                migrated().await?;
                assert_eq!(are_there().await?, SHELVES);
            }
        }

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// Does what the migration `says` to do for a table of the application's own, `table`: gives it and its indexes other names,
/// as somebody at the database's own prompt does it.
async fn gives_way(says: &str, table: &str) -> laravel::Result<()> {
    assert!(
        says.contains("If the application has a table, a view or a sequence of that name for itself"),
        "{says}"
    );
    let (schema, name) = table.rsplit_once('.').unwrap_or(("", table));
    let indexes = named(says, "They are ");
    if database().0 == "sqlite" {
        assert!(says.contains("drop each before that"), "{says}");
        for index in &indexes {
            runs(&format!("DROP INDEX {}", quoted(index))).await?;
        }
    }
    let renames = if ["mysql", "mariadb"].contains(&database().0.as_str()) {
        format!("RENAME TABLE {} TO {}", quoted(table), quoted("the application's"))
    } else {
        format!(
            "ALTER TABLE {} RENAME TO {}",
            quoted(table),
            quoted("the application's")
        )
    };
    runs(&renames).await?;
    for (number, index) in indexes.iter().enumerate() {
        let other = quoted(&format!("{number} of {}", name.len()));
        if database().0 == "sqlite" {
            runs(&format!(
                "CREATE INDEX {other} ON {} (name)",
                quoted("the application's")
            ))
            .await?;
        } else {
            let index = if schema.is_empty() {
                quoted(index)
            } else {
                format!("{}.{}", quoted(schema), quoted(index))
            };
            runs(&format!("ALTER INDEX {index} RENAME TO {other}")).await?;
        }
    }

    Ok(())
}

/// What a package's migration does that makes one table.
async fn makes(table: &str) -> laravel::Result<()> {
    db::transaction(async |tx| {
        begin_again(tx, &[table]).await?;
        tx.schema()
            .create(table, |table| {
                table.id();
                table.string("name").unique();
                table.string("room").default("");
            })
            .await
    })
    .await
}

/// An application's own table of that name, with rows and without: it is as it was, and has the package's beside it
/// once somebody did as the migration says. So it is whatever its name is: a word of the database's own, one with a capital
/// or a sign in it, one as long as a name may be, and one in a schema of its own.
#[laravel::test]
async fn a_table_of_the_applications_own_stays_as_it_is() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_tables_own").await?;
    app.scope(async || {
        let long = "b".repeat(52);
        let mut names = vec!["shelves", "order", "Shelves", "shelf-books", &*long];
        if database().0 == "postgres" {
            runs("CREATE SCHEMA shop").await?;
            // Nobody has to know that this is there: the name is for whoever gives it.
            runs("CREATE TYPE shelves_own AS ENUM ('a')").await?;
            names.push("shop.shelves");
        }
        for table in names {
            for rows in [0, 1] {
                drops(&[table]).await?;
                let own = if table.starts_with("shop.") {
                    "shop.the application's"
                } else {
                    "the application's"
                };
                drops(&[own]).await?;
                makes(table).await?;
                for _ in 0..rows {
                    db::table(table.to_owned())
                        .insert(values! { name: "Mine", room: "Hall" })
                        .await?;
                }
                let says = makes(table).await.expect_err("it is there").to_string();
                assert!(says.contains(&format!("({table})")), "{says}");
                assert!(!says.contains("cut short") || rows == 0, "{says}");
                assert_eq!(
                    db::table(table.to_owned()).count().await?,
                    rows,
                    "nothing is done to it"
                );
                gives_way(&says, table).await?;
                makes(table).await?;
                assert_eq!(db::table(table.to_owned()).count().await?, 0);
                let halls = db::table(own).filter(col("room").eq("Hall")).count().await?;
                assert_eq!(halls, rows, "{says}");
                // The next name may give its indexes the names of this one's.
                drops(&[table, own]).await?;
            }
        }

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// A view that the application gave the name of a table which a migration makes: that is said before the first one is
/// made, and it is as it was.
#[laravel::test]
async fn a_view_that_is_in_the_way_is_told_of_before_anything_is_made() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_tables_view").await?;
    app.scope(async || {
        runs("CREATE VIEW shelf_books AS SELECT 7 AS n").await?;
        let says = migrated().await.expect_err("the name is taken").to_string();
        assert!(says.contains("(shelf_books)"), "{says}");
        assert!(says.contains("a table, a view or a sequence of that name"), "{says}");
        assert!(!says.contains("drop"), "a view is what no run left: {says}");
        assert_eq!(are_there().await?, [""; 0], "nothing was made");
        let kept: Option<i64> = db::table("shelf_books").value("n").await?;
        assert_eq!(kept, Some(7));

        let says = if database().0 == "sqlite" {
            "DROP VIEW shelf_books"
        } else if database().0 == "postgres" {
            "ALTER VIEW shelf_books RENAME TO own_books"
        } else {
            "RENAME TABLE shelf_books TO own_books"
        };
        runs(says).await?;
        migrated().await?;
        assert_eq!(are_there().await?, SHELVES);

        // Beside a table that a run left, it isn't one of those to drop.
        drops(&["shelf_books"]).await?;
        runs("CREATE VIEW shelf_books AS SELECT 7 AS n").await?;
        let says = migrated().await.expect_err("both names are taken").to_string();
        assert!(says.contains("(shelves, shelf_books)"), "{says}");
        if ["mysql", "mariadb"].contains(&database().0.as_str()) {
            assert_eq!(named(&says, "drop them, in this order: "), ["shelves"], "{says}");
        }

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// On MariaDB a sequence has its name among those of the tables.
#[laravel::test]
async fn a_sequence_that_is_in_the_way_is_told_of_before_anything_is_made() -> laravel::Result<()> {
    if database().0 != "mariadb" {
        return Ok(());
    }
    let app = on_a_database_of_its_own("admin_tables_sequence").await?;
    app.scope(async || {
        runs("CREATE SEQUENCE shelf_books START WITH 7").await?;
        let says = migrated().await.expect_err("the name is taken").to_string();
        assert!(says.contains("(shelf_books)"), "{says}");
        assert!(says.contains("a table, a view or a sequence of that name"), "{says}");
        assert!(!says.contains("drop"), "a sequence is what no run left: {says}");
        assert_eq!(are_there().await?, [""; 0], "nothing was made");
        // An application may name a table with its database, as in `TAGS_TABLE`, and that may be another than its own.
        runs("CREATE OR REPLACE DATABASE admin_tables_beside").await?;
        runs("CREATE SEQUENCE admin_tables_beside.own_books").await?;
        for (name, is_taken) in [
            ("admin_tables_sequence.shelf_books", true),
            ("admin_tables_beside.own_books", true),
            ("admin_tables_beside.shelf_books", false),
            ("own_books", false),
        ] {
            let looks = db::transaction(async |tx| otwdesign_admin::begin_again(tx, &[name]).await).await;
            let says = looks.err().map(|error| error.to_string()).unwrap_or_default();
            assert_eq!(says.contains(&format!("({name})")), is_taken, "{name}: {says}");
        }
        runs("DROP DATABASE admin_tables_beside").await?;

        runs("RENAME TABLE shelf_books TO own_books").await?;
        migrated().await?;
        assert_eq!(are_there().await?, SHELVES);
        let next: Option<i64> = db::default_connection()?
            .query("SELECT NEXTVAL(own_books) AS n")
            .select()
            .await?
            .first()
            .map(|row| row.try_get("n"))
            .transpose()?;
        assert_eq!(next, Some(7), "it is as it was");

        Ok::<_, laravel::Error>(())
    })
    .await
}
