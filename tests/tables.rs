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

/// Types `statements` on one connection, and reads on after an error, as somebody at a database's own prompt does. Says
/// whether everything went through.
async fn types(statements: &str) -> laravel::Result<bool> {
    let mut went_through = true;
    let database = db::default_connection()?;
    for statement in statements.split_inclusive(';') {
        let statement = AssertSqlSafe(statement.trim().to_owned());
        went_through &= database.query(statement).unprepared().await.is_ok();
    }

    Ok(went_through)
}

/// What is printed between backquotes and isn't `migrate`.
fn printed(says: &str) -> Vec<&str> {
    let printed = says.split('`').skip(1).step_by(2);

    printed.filter(|told| *told != "migrate").collect()
}

/// Types all of that.
async fn types_all_of_it(says: &str) -> laravel::Result<bool> {
    types(&printed(says).concat()).await
}

/// How many rows there are of the application's own, in whichever table they are.
async fn halls() -> laravel::Result<Vec<(String, u64)>> {
    let mut found = Vec::new();
    for table in ["shelves", "shelves_own", "shelves_own_2"] {
        let halls = db::table(table).filter(col("room").eq("Hall")).count().await;
        found.extend(halls.ok().map(|halls| (table.to_owned(), halls)));
    }

    Ok(found)
}

async fn a_table_of_its_own(rows: u64) -> laravel::Result<()> {
    drops(&["shelf_books", "shelves", "shelves_own", "shelves_own_2"]).await?;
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

    Ok(())
}

/// An application's own table of that name, with rows and without: it is as it was, and has the package's beside it
/// once somebody did as the migration says.
#[laravel::test]
async fn a_table_of_the_applications_own_stays_as_it_is() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_tables_own").await?;
    app.scope(async || {
        for rows in [0, 1] {
            a_table_of_its_own(rows).await?;
            let says = migrated().await.expect_err("it is there").to_string();
            assert_eq!(halls().await?, [("shelves".to_owned(), rows)]);
            assert!(!says.contains("cut short") || rows == 0, "{says}");
            let says = &says[says.find("for itself").expect(&says)..];
            assert!(types_all_of_it(says).await?, "{says}");
            migrated().await?;
            assert_eq!(db::table("shelves").count().await?, 0);
            assert_eq!(halls().await?, [("shelves_own".to_owned(), rows)]);
        }

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// The name that is proposed is taken, before it is printed or after: by an earlier try, or by the application.
/// Whoever types what is printed to its end, whatever the database says to it, has every row still.
#[laravel::test]
async fn no_row_is_lost_by_doing_what_a_migration_says() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_tables_taken").await?;
    app.scope(async || {
        for is_taken_before in [true, false] {
            a_table_of_its_own(1).await?;
            if is_taken_before {
                runs("CREATE TABLE shelves_own (note INTEGER)").await?;
            }
            let says = migrated().await.expect_err("it is there").to_string();
            let own = if is_taken_before {
                "shelves_own_2"
            } else {
                "shelves_own"
            };
            assert!(says.contains(own), "{says}");
            if !is_taken_before {
                runs("CREATE TABLE shelves_own (note INTEGER)").await?;
            }
            let went_through = types_all_of_it(&says).await?;
            let there: u64 = halls().await?.iter().map(|(_, halls)| halls).sum();
            assert_eq!((went_through, there), (is_taken_before, 1), "{says}");
        }

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// Whatever else the application has there: names as long as they may be, two of which begin alike, and a view of the name
/// that would be proposed.
#[laravel::test]
async fn what_a_migration_says_works_with_long_names_and_beside_a_view() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_tables_long").await?;
    app.scope(async || {
        a_table_of_its_own(1).await?;
        let long = "shelves_by_the_room_they_stand_in_and_by_the_name_they_have_xx";
        assert_eq!(long.len(), 62);
        for (number, column) in ["room", "name"].into_iter().enumerate() {
            runs(&format!("CREATE INDEX {long}{number} ON shelves ({column})")).await?;
        }
        runs("CREATE VIEW shelves_own AS SELECT 1 AS note").await?;
        let says = migrated().await.expect_err("it is there").to_string();
        assert!(
            types_all_of_it(&says[says.find("for itself").expect(&says)..]).await?,
            "{says}"
        );
        migrated().await?;
        assert_eq!(halls().await?, [("shelves_own_2".to_owned(), 1)]);
        runs("DROP VIEW shelves_own").await?;

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// On PostgreSQL the names of the indexes are the schema's. One that is taken meanwhile keeps all of it from being done,
/// and no table is left with half of its names.
#[laravel::test]
async fn what_a_migration_says_is_done_whole_or_not_at_all() -> laravel::Result<()> {
    if database().0 != "postgres" {
        return Ok(());
    }
    let app = on_a_database_of_its_own("admin_tables_whole").await?;
    app.scope(async || {
        a_table_of_its_own(1).await?;
        let says = migrated().await.expect_err("it is there").to_string();
        runs("CREATE TABLE shelves_name_unique_own (note INTEGER)").await?;
        assert!(!types_all_of_it(&says).await?, "{says}");
        assert_eq!(halls().await?, [("shelves".to_owned(), 1)]);
        runs("DROP TABLE shelves_name_unique_own").await?;

        Ok::<_, laravel::Error>(())
    })
    .await
}

/// SQLite takes an index away by its name alone, which the package's own has from then on. So that is no part of what
/// renames the table: whoever types that a second time takes nothing away.
#[laravel::test]
async fn renaming_a_table_twice_takes_no_index_of_the_new_one() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_tables_twice").await?;
    app.scope(async || {
        a_table_of_its_own(1).await?;
        let says = migrated().await.expect_err("it is there").to_string();
        let says = &says[says.find("for itself").expect(&says)..];
        assert!(types_all_of_it(says).await?, "{says}");
        migrated().await?;
        assert!(!types(printed(says)[0]).await?, "it is renamed already");
        let twice = async || db::table("shelves").insert(values! { name: "New" }).await;
        twice().await?;
        assert!(twice().await.is_err(), "the package's own index is there");

        Ok::<_, laravel::Error>(())
    })
    .await
}
