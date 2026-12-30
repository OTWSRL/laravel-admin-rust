/// Halls to rent, for the tests of a field for a number: an `integer` column, which has to hold what the field takes.
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("halls", |table| {
            table.id();
            table.string("name");
            table.integer("room").nullable();
        })
        .await
}
