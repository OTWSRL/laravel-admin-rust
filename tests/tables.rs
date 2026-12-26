//! Tables that are there before the migration that makes them has run: what a run of `migrate` left that was cut short, on
//! MySQL and MariaDB, or the application's own. Nothing of them is dropped, and what the migration says to do makes it good,
//! run as it is printed: for the admin's own table and for a package's.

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

/// Does what stands between backquotes in `says` and begins with `word`, each statement as it is printed.
async fn does_as_told(says: &str, word: &str) -> laravel::Result<()> {
    let told = says.split('`').find(|told| told.starts_with(word));
    for statement in told.expect(says).split_inclusive(';') {
        runs(statement.trim()).await?;
    }

    Ok(())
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
        runs(&format!("DROP TABLE IF EXISTS {table}")).await?;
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

        // A package's, cut after its first table and after its second.
        for made in [1, 2] {
            drops(&["shelf_books", "shelves"]).await?;
            let left = &SHELVES[..made];
            for table in left {
                runs(&format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY)")).await?;
            }
            let says = migrated().await.expect_err("they are there").to_string();
            assert_eq!(are_there().await?, left, "nothing is dropped");
            assert!(says.contains(&format!("({})", left.join(", "))), "{says}");
            assert_eq!(says.contains("cut short"), keeps_each_table, "{says}");
            if keeps_each_table {
                does_as_told(&says, "DROP").await?;
                migrated().await?;
                assert_eq!(are_there().await?, SHELVES);
            }
        }

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// An application's own table of that name, with rows and without: it is as it was, and has the package's beside it once
/// somebody did as the migration says.
#[laravel::test]
async fn a_table_of_the_applications_own_stays_as_it_is() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_tables_own").await?;
    app.scope(async || {
        for rows in [0, 1] {
            drops(&["shelf_books", "shelves", "shelves_own"]).await?;
            db::transaction(async |tx| {
                tx.schema()
                    .create("shelves", |table| {
                        table.id();
                        table.string("name").unique();
                        table.string("room").default("");
                    })
                    .await
            })
            .await?;
            for _ in 0..rows {
                db::table("shelves")
                    .insert(values! { name: "Mine", room: "Hall" })
                    .await?;
            }
            let says = migrated().await.expect_err("it is there").to_string();
            assert_eq!(db::table("shelves").filter(col("room").eq("Hall")).count().await?, rows);
            assert!(!says.contains("cut short") || rows == 0, "{says}");
            does_as_told(&says, "CREATE").await?;
            migrated().await?;
            assert_eq!(db::table("shelves").count().await?, 0);
            assert_eq!(
                db::table("shelves_own").filter(col("room").eq("Hall")).count().await?,
                rows
            );
        }

        Ok::<_, laravel::Error>(())
    })
    .await
}
