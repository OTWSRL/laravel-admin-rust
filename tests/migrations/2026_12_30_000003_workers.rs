/// Users who sign in with a number of the application's own, which may be another one's id. Only the tests of a command that
/// is told of somebody read this table.
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("workers", |table| {
            table.id();
            table.string("number").unique();
            table.string("name");
            table.string("email");
            table.string("password");
            table.remember_token();
        })
        .await
}
