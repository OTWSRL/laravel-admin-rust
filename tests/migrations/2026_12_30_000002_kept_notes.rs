/// Notes that people keep, for the tests of what becomes of them when their owner is deleted.
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("kept_notes", |table| {
            table.id();
            table.big_integer("owner_id");
            table.string("text");
        })
        .await
}
