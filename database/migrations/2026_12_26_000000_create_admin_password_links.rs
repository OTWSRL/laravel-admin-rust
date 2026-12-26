//! What is kept about the mails that help somebody who lost their password. No link and nothing one
//! could be made from is among it. A person is named by their key in the users table, without a
//! foreign key: that table is the application's, and its name isn't known when this one is made.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    crate::begin_again(tx, &["admin_password_links"]).await?;
    tx.schema()
        .create("admin_password_links", |table| {
            table.id();
            // As text: an application's keys may be larger than any column of whole numbers holds.
            table.string("user_id").length(20).unique();
            // How many links went out in a row, when the last one did, in milliseconds since 1970,
            // and what the account was when it did: a password or an address set since ends the row.
            table.integer("sent").default(0);
            table.big_integer("sent_at").default(0);
            table.string("sent_for").length(64).nullable();
            // Which password was last set by a link that was mailed, and whether that has stopped to
            // matter: its owner signed in all the way with it, say.
            table.string("by_mail").length(64).nullable();
            table.boolean("by_mail_over").default(false);
        })
        .await
}
