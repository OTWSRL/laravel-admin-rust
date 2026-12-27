/// Users who can have the framework's own two-factor sign-in on. Only the tests of what the admin
/// does with such a user model read this table.
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("keepers", |table| {
            table.id();
            table.string("name");
            table.string("email").unique();
            table.string("password");
            table.remember_token();
            table.text("two_factor").nullable();
        })
        .await
}
