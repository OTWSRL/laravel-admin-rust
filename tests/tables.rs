//! A run of `migrate` that was cut short, which on MySQL and MariaDB leaves the tables it had made: the next run
//! makes them whole, for the admin's own table and for a package's.

mod common;

use common::*;
use laravel::db::{self, Transaction, col, values};
use laravel::testing::prelude::*;
use otwdesign_admin::begin_again;

/// What a package's migration does: two tables, the second of which points at the first.
async fn shelves(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    begin_again(tx, &["shelves", "shelf_books"]).await?;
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

#[laravel::test]
async fn a_migration_that_was_cut_short_is_made_good_by_the_next_run() -> laravel::Result<()> {
    let app = on_a_database_of_its_own("admin_tables").await?;
    app.scope(async || {
        // The admin's own, cut between its table and the note that it was made.
        for _ in 0..2 {
            app.command("migrate --force").await.assert_exit_code(0);
            assert_eq!(db::table("admin_password_links").count().await?, 0);
            let noted =
                db::table("migrations").filter(col("migration").eq("2026_12_26_000000_create_admin_password_links"));
            assert_eq!(noted.delete().await?, 1);
        }
        // Rows that somebody wrote are never dropped for it.
        db::table("admin_password_links")
            .insert(values! { user_id: "7" })
            .await?;
        app.command("migrate --force").await.assert_exit_code(1);
        assert_eq!(db::table("admin_password_links").count().await?, 1);
        db::table("admin_password_links").delete().await?;
        app.command("migrate --force").await.assert_exit_code(0);

        // A package's, wherever it was cut.
        for made in 0..=2 {
            db::transaction(async move |tx| {
                for table in ["shelf_books", "shelves"] {
                    tx.schema().drop_if_exists(table).await?;
                }
                for (nth, table) in ["shelves", "shelf_books"].into_iter().enumerate() {
                    if nth < made {
                        tx.schema()
                            .create(table, |table| {
                                table.id();
                            })
                            .await?;
                    }
                }
                Ok(())
            })
            .await?;
            db::transaction(async |tx| shelves(tx).await).await?;
            let named = db::table("shelves").filter(col("name").eq("x"));
            assert_eq!(named.count().await?, 0, "{made}");
        }
        // One with a row keeps the others too.
        db::table("shelves").insert(values! { name: "Mine" }).await?;
        let refused = db::transaction(async |tx| shelves(tx).await)
            .await
            .expect_err("somebody's row");
        assert!(
            refused.to_string().contains("`shelves` is there already and has rows"),
            "{refused}"
        );
        assert_eq!(db::table("shelves").count().await?, 1);
        assert_eq!(db::table("shelf_books").count().await?, 0);
        db::transaction(async |tx| {
            for table in ["shelf_books", "shelves"] {
                tx.schema().drop(table).await?;
            }
            Ok(())
        })
        .await
    })
    .await
}
