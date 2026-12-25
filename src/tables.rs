//! Tables that a run of `migrate` left behind when it was cut short.

use laravel::db::{AssertSqlSafe, Transaction};

/// Lets a migration that makes `tables` run again after a run of it that was cut short, by a deployment that was
/// stopped, say. Call it before the first of them is made.
///
/// MySQL and MariaDB keep each table as it is made, whatever becomes of the migration, so the next run finds some of
/// them there, perhaps without their indexes, and would fail at the first. Those are dropped, and the migration makes
/// them anew. Nothing is written into a package's tables before its migration is over, so when one of them has a row
/// it is something else's: then nothing is dropped, and the migration fails and says what to do.
///
/// A table with a row in it from the start isn't one for this: make it, and its row, when it isn't there.
///
/// ```ignore
/// pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
///     otwdesign_admin::begin_again(tx, &["forms", "form_answers"]).await?;
///     tx.schema().create("forms", |table| { .. }).await?;
///     tx.schema().create("form_answers", |table| { .. }).await
/// }
/// ```
///
/// # Errors
///
/// Fails when one of the tables has a row, or the database can't be asked.
pub async fn begin_again(tx: &mut Transaction<'_>, tables: &[&'static str]) -> laravel::Result<()> {
    let mut left = Vec::new();
    for &table in tables {
        if !tx.schema().has_table(table).await? {
            continue;
        }
        let row = AssertSqlSafe(format!("SELECT 1 FROM {table} LIMIT 1"));
        if tx.query(row).scalar::<i64>().await?.is_some() {
            return Err(laravel::Error::msg(format!(
                "The table `{table}` is there already and has rows, though the migration that makes it has never come to \
                 its end. Nothing was changed. Look at what the table holds. Rename it and run `migrate` again, which \
                 then makes the table."
            )));
        }
        left.push(table);
    }
    // The one that was made last may point at one before it.
    for table in left.into_iter().rev() {
        tx.schema().drop(table).await?;
    }

    Ok(())
}
