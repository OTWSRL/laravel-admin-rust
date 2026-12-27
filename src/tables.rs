//! Tables that are there before the migration that makes them has run.

use laravel::db::schema::Index;
use laravel::db::{self, Driver, Transaction};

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
/// Fails when one of the tables is there, or a view or a sequence of that name, or the database can't be asked.
pub async fn begin_again(tx: &mut Transaction<'_>, tables: &[&str]) -> laravel::Result<()> {
    let (mut there, mut others, mut has_rows, mut indexes) = (Vec::new(), Vec::new(), false, Vec::new());
    for &table in tables {
        if !tx.schema().has_table(table).await? {
            // No run of a migration leaves one of these, so whose it is is known.
            if tx.schema().has_view(table).await? || is_a_sequence(tx, table).await? {
                others.push(table);
            }
            continue;
        }
        there.push(table);
        has_rows |= tx.scope(async |_| db::table(table.to_owned()).exists().await).await?;
        indexes.extend(tx.schema().indexes(table).await?);
    }
    if there.is_empty() && others.is_empty() {
        return Ok(());
    }

    Err(laravel::Error::msg(what_to_do(
        tx.driver(),
        &there,
        &others,
        has_rows,
        &indexes,
    )))
}

/// Whether the name is a sequence's. On MariaDB that has it among those of the tables, and the tables before it would be
/// made and kept. PostgreSQL keeps none of them, and says itself what is in the way.
async fn is_a_sequence(tx: &mut Transaction<'_>, name: &str) -> laravel::Result<bool> {
    if tx.driver() != Driver::MariaDb {
        return Ok(false);
    }
    let (schema, name) = name
        .split_once('.')
        .map_or((None, name), |(schema, name)| (Some(schema), name));
    let sequences = "select count(*) from information_schema.tables \
                     where table_schema = coalesce(?, database()) and table_type = 'SEQUENCE' and table_name = ?";
    let there: Option<i64> = tx
        .query(sequences)
        .bind(schema.map(str::to_owned))
        .bind(name.to_owned())
        .scalar()
        .await?;

    Ok(there > Some(0))
}

/// It names what is in the way and prints no words for the database: those would have to be right for every name, schema
/// and kind of index that an application may have.
fn what_to_do(driver: Driver, there: &[&str], others: &[&str], has_rows: bool, indexes: &[Index]) -> String {
    let named = |names: &mut dyn Iterator<Item = &str>| {
        let names: Vec<_> = names.map(|name| format!("`{name}`")).collect();

        names.join(", ")
    };
    let mut says = format!(
        "This migration makes tables that are there already ({}), and it has never come to its end. Nothing was changed.",
        [there, others].concat().join(", ")
    );
    let keeps_each_table = matches!(driver, Driver::MySql | Driver::MariaDb) && !there.is_empty();
    if keeps_each_table && !has_rows {
        // The one that is made last may point at one before it.
        says += &format!(
            " If another copy of the application is running `migrate` at this moment, wait for it and run `migrate` again. \
             If a run of it was cut short, these are what it left, without a row in them: drop them, in this order: {}. Then \
             run `migrate` again.",
            named(&mut there.iter().rev().copied())
        );
    }
    says += " If the application has a table, a view or a sequence of that name for itself, give it another name in the \
             database, and in whatever reads it, and then run `migrate` again: all that is in it stays.";
    let theirs = indexes.iter().filter(|index| match driver {
        // The names of indexes are each table's own.
        Driver::MySql | Driver::MariaDb => false,
        // It makes these by itself, and names them after the table.
        Driver::Sqlite => !index.primary && !index.name.starts_with("sqlite_"),
        Driver::Postgres => true,
    });
    let theirs = named(&mut theirs.map(|index| &*index.name));
    if !theirs.is_empty() {
        says += &match driver {
            Driver::Sqlite => format!(
                " Its indexes keep their names, which the new table may need, and SQLite can't rename one: drop each \
                 before that, and make it again by another name after it. They are {theirs}."
            ),
            _ => format!(
                " Its indexes keep their names, which the new table may need: give each another one as well. They are \
                 {theirs}."
            ),
        };
    }
    if keeps_each_table {
        says += " Its foreign keys keep their names: where the new table has one of the same name, `migrate` says so.";
    }

    says
}
