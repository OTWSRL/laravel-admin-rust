/// Users whose sign-in id is another column than their key: `number`. Only the tests of what
/// the admin does with such a user model read this table.
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("members", |table| {
            table.id();
            table.big_integer("number").unique();
            table.string("name");
            table.string("email").unique();
            table.string("password");
            table.remember_token();
        })
        .await
}
