//! A table that holds formatted text in real columns, for the tests of what a database does
//! with a text that doesn't fit: `teaser` is a `varchar(255)`, `body` a `TEXT`. On MySQL and
//! MariaDB `folded` is a `TEXT` in `tis620`, a character set in which those servers keep another
//! character in place of one above U+FFFF. On PostgreSQL a trigger makes `folded` keep another
//! character too, the one a database in `EUC_JP` keeps.
use laravel::db::Driver;

pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("clips", |table| {
            table.id();
            table.string("title");
            table.string("teaser");
            table.text("body");
        })
        .await?;
    let folded = match tx.driver() {
        Driver::MySql | Driver::MariaDb => "alter table clips add folded text character set tis620 null",
        Driver::Postgres | Driver::Sqlite => "alter table clips add folded text null",
    };
    tx.query(folded).statement().await?;
    // PostgreSQL keeps another character only in a database of another encoding: in `EUC_JP` the
    // broken bar U+00A6 comes back as U+FFE4. A test's database is in UTF-8, so a trigger does to
    // this one column what that encoding does to every one.
    if tx.driver() == Driver::Postgres {
        for statement in [
            "create function clips_fold() returns trigger language plpgsql as $$ begin \
             new.folded := translate(new.folded, U&'\\00A6', U&'\\FFE4'); return new; end $$",
            "create trigger clips_fold before insert or update on clips for each row execute function clips_fold()",
        ] {
            tx.query(statement).statement().await?;
        }
    }

    Ok(())
}
