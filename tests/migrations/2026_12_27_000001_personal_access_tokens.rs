/// The framework's table for personal access tokens, for the test of what one opens in the admin.
/// Its own macro ties the table to one named `users`, which the tests' applications don't have.
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("personal_access_tokens", |table| {
            table.id();
            table.foreign_id("user_id").index();
            table.string("name");
            table.string("token").length(64);
            table.text("scopes");
            table.timestamp("last_used_at").nullable();
            table.timestamp("expires_at").nullable();
            table.timestamp("created_at");
        })
        .await
}
