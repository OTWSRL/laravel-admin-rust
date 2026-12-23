//! A table that holds formatted text in real columns, for the tests of what a database does
//! with a text that doesn't fit: `teaser` is a `varchar(255)`, `body` a `TEXT`.
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("clips", |table| {
            table.id();
            table.string("title");
            table.string("teaser");
            table.text("body");
        })
        .await
}
