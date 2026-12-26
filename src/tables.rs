//! Tables that are there before the migration that makes them has run.

use laravel::db::{AssertSqlSafe, Driver, Transaction};

/// Says what to do when some of `tables`, which a migration is about to make, are there already. Call it before the
/// first of them is made: by itself the migration would fail at that one, with the database's own words.
///
/// MySQL and MariaDB keep each table as it is made, whatever becomes of the migration. So a run that was cut short, by
/// a deployment that was stopped, say, leaves some of them, perhaps without their indexes, and so does one that
/// another copy of the application is in the middle of. A table that is there may as well be the application's own.
/// Nobody can tell these apart from here, so nothing is dropped: the migration fails, and its error says what each
/// needs.
///
/// A table that may be there, and is another's then, isn't one for this: look for it, and make it when it isn't there.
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
/// Fails when one of the tables is there, or the database can't be asked.
pub async fn begin_again(tx: &mut Transaction<'_>, tables: &[&str]) -> laravel::Result<()> {
    let (mut empty, mut with_rows) = (Vec::new(), Vec::new());
    for &table in tables {
        if !tx.schema().has_table(table).await? {
            continue;
        }
        let row = AssertSqlSafe(format!("SELECT 1 FROM {table} LIMIT 1"));
        if tx.query(row).scalar::<i64>().await?.is_some() {
            with_rows.push(table);
        } else {
            empty.push(table);
        }
    }
    let Some(table) = with_rows.first().or_else(|| empty.first()) else {
        return Ok(());
    };
    let gives_way = gives_way(tx, table).await?;

    Err(laravel::Error::msg(what_to_do(
        tx.driver(),
        (&empty, &with_rows),
        &gives_way,
    )))
}

/// How `table` is given a name that nothing has yet, with all that is in it, and is out of the way of another of its
/// name. Whoever types it to its end loses nothing where a part of it fails, since nothing in it drops or copies a
/// row.
///
/// The names of indexes are each table's own on MySQL and MariaDB. Elsewhere the new table needs them as well:
/// PostgreSQL gives them others, and SQLite can only have them made again.
async fn gives_way(tx: &mut Transaction<'_>, table: &str) -> laravel::Result<String> {
    let mut apart = "_own".to_owned();
    let mut more = 2;
    while tx.schema().has_table(format!("{table}{apart}")).await? {
        apart = format!("_own_{more}");
        more += 1;
    }
    let driver = tx.driver();
    if matches!(driver, Driver::MySql | Driver::MariaDb) {
        return Ok(format!("RENAME TABLE {table} TO {table}{apart};"));
    }
    let mut says = format!("ALTER TABLE {table} RENAME TO {table}{apart};");
    for index in tx.schema().indexes(table).await? {
        let name = index.name;
        if driver == Driver::Postgres {
            says += &format!(" ALTER INDEX \"{name}\" RENAME TO \"{name}{apart}\";");
        } else if !index.primary && !name.starts_with("sqlite_") {
            says += &format!(" DROP INDEX \"{name}\";");
        }
    }

    Ok(if driver == Driver::Postgres {
        format!("BEGIN; {says} COMMIT;")
    } else {
        says
    })
}

fn what_to_do(driver: Driver, (empty, with_rows): (&[&str], &[&str]), gives_way: &str) -> String {
    // The one that is made last may point at one before it.
    let drops = |tables: &[&str]| {
        let drops: Vec<_> = tables
            .iter()
            .rev()
            .map(|table| format!("DROP TABLE {table};"))
            .collect();

        drops.join(" ")
    };
    let all = [empty, with_rows].concat().join(", ");
    let mut says = format!(
        "This migration makes tables that are there already ({all}), and it has never come to its end. Nothing was \
         changed."
    );
    if matches!(driver, Driver::MySql | Driver::MariaDb) && with_rows.is_empty() {
        says += &format!(
            " If another copy of the application is running `migrate` at this moment, wait for it and run `migrate` again. \
             If a run of it was cut short, these are what it left, without a row in them: run `{}` in the database, and \
             then `migrate` again.",
            drops(empty)
        );
    }
    says += &format!(
        " If the application has a table of that name for itself, it needs another one, and so does whatever reads it: run \
         `{gives_way}` in the database, and then `migrate` again. All that is in it stays."
    );
    says += match driver {
        Driver::Sqlite if gives_way.contains("DROP INDEX") => " Then make those indexes again, by other names.",
        Driver::MySql | Driver::MariaDb => {
            " (Its foreign keys keep their names. Where the new table has one of the same name, `migrate` says so.)"
        }
        _ => "",
    };

    says
}
