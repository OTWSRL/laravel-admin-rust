//! Whether the password somebody signs in with was set by a link that was mailed to them.
//!
//! Such a password proves that whoever types it had the person's mailbox, and nothing else. So a
//! step after the password ([`SignInStep`](crate::SignInStep)) that sends its codes to that same
//! mailbox asks whoever has it for nothing they don't have. The admin therefore says to the step
//! where the password came from: [`Person::password_came_by_mail`](crate::Person::password_came_by_mail).
//! What the step does with it is the step's.
//!
//! It is so from the moment the password is set until one of these:
//!
//! - the person signed in all the way with it, the step included;
//! - somebody who manages users set a new password for them on the Users screen, or whoever runs the
//!   application's commands did with `admin:new-password`;
//! - a package said so with [`forget`]: a manager took their second step away, say.
//!
//! That the password is another one by now does **not** end it. Whoever has the mailbox and the
//! password it got them may be able to change that password on a page of the application's own,
//! which asks for no second step, and would be rid of it that way.
//!
//! It is noted for the admin's own page, and for any page of the application's that sets a password
//! with the framework's `Passwords`, in the framework's own event for it. It is noted while an
//! application has a step, and by no other.
//!
//! Everything the admin decides about this is in this file.

use laravel::auth::events::PasswordReset;
use laravel::db::{self, Builder, col, values};
use laravel::event::Event;
use laravel::model::Deleted;

use crate::access::{Hold, everyone, password_mark};
use crate::behind::transaction_within;
use crate::registry::Admin;
use crate::reset_link::Keys;
use crate::sign_in::Person;
use crate::user::AdminUser;

/// The admin's own table. It also counts the links that were sent: see `lost_password`.
pub(crate) const TABLE: &str = "admin_password_links";
/// How long it may take to note a sign-in, in seconds, the wait for the account's row included. Nobody waits for it.
const NOTED_WITHIN: u16 = 12;

/// The person's row, by their key as text.
pub(crate) fn row(user: &str) -> Builder {
    db::table(TABLE).filter(col("user_id").eq(user.to_owned()))
}

/// Notes that the password `user` has now was set by a link that was mailed. In the change that
/// sets it, or right after it.
pub(crate) async fn note<U: AdminUser>(user: &U) -> laravel::Result<()> {
    if laravel::resolve::<Admin>().await?.step().is_none() {
        return Ok(());
    }
    let password = Keys::of_the_application()?.password(user);
    db::table(TABLE)
        .upsert(
            values! { user_id: user.auth_id().to_string(), by_mail: password, by_mail_over: false },
            ["user_id"],
            ["by_mail", "by_mail_over"],
        )
        .await?;

    Ok(())
}

/// Whether the password of the person with this key came by mail, and they haven't signed in all
/// the way since. One statement.
pub(crate) async fn is_so(user: &str) -> laravel::Result<bool> {
    noted(user).use_write_connection().exists().await
}

/// The person's row, while their password is one that came by mail.
fn noted(user: &str) -> Builder {
    row(user).filter(col("by_mail").is_not_null() & col("by_mail_over").eq(false))
}

/// Ends it for the person with the key `user`, as [`Person::id`](crate::Person::id) gives it: their
/// password counts as any other from now on, whatever set it. For a package's own way to help
/// somebody who can't pass its step, behind whatever that way asks of who uses it: a manager who
/// resets it, or a command on the server. Inside a transaction it is part of it.
///
/// `true` when there was something to end: a command can say then that it helped.
///
/// # Errors
///
/// Fails with the database.
pub async fn forget(user: &str) -> laravel::Result<bool> {
    // Which password it was stays noted: the framework's event for it may come a moment later.
    let ended = noted(user).update(values! { by_mail_over: true }).await?;

    Ok(ended > 0)
}

/// Notes that `user` signed in all the way: the step asked nothing of them, or what they typed was
/// right. `person` is who the step was asked about. When the step asked where the password came
/// from, and it didn't come by mail, there is nothing to note.
///
/// The person doesn't wait for it, and it fails for nobody: what isn't noted is noted the next time.
pub(crate) fn signed_in<U: AdminUser>(person: &Person, user: &U) {
    if person.known_by_mail() == Some(false) {
        return;
    }
    let (id, password) = (user.auth_id().to_string(), password_mark(user));
    let noted = laravel::task::background(async move {
        if !is_so(&id).await? {
            return Ok(());
        }
        transaction_within(NOTED_WITHIN, async |_| {
            // The account is held first, as wherever both are written. Another password by now is
            // not the one that was signed in with: a link that was used this moment stays noted.
            let Some(key) = crate::users::key::<U>(&id) else {
                return Ok(());
            };
            let now = Hold::AsItIs.on(everyone::<U>()?.filter(U::META.key.eq(key)));
            if let Some(now) = now.first::<U>().await?
                && password_mark(&now) == password
            {
                row(&id).update(values! { by_mail_over: true }).await?;
            }

            Ok(())
        })
        .await
    });
    if let Err(error) = noted {
        tracing::warn!(user = %person.id(), %error, "Admin sign-in: it couldn't be noted that a password that came by mail was used, so the next sign-in is asked as if it wasn't");
    }
}

/// The framework's own reset, which a page of the application's makes: it says so once the password
/// is set. The admin's page says it too, for whoever else listens, and has noted it by then.
pub(crate) async fn was_reset<U: AdminUser>(event: Event<PasswordReset<U>>) -> laravel::Result<()> {
    if laravel::resolve::<Admin>().await?.step().is_none() {
        return Ok(());
    }
    let id = event.user.auth_id().to_string();
    let noted: Option<Option<String>> = row(&id).use_write_connection().value("by_mail").await?;
    if noted.flatten() == Some(Keys::of_the_application()?.password(&event.user)) {
        return Ok(());
    }

    note(&event.user).await
}

/// A user who is deleted leaves nothing here. It runs inside the transaction that deletes them, and [`goes_after`] once
/// that is through.
///
/// That transaction is the application's, and may go on for as long as it likes. MySQL and MariaDB lock the place where a
/// row belongs that they don't find, and the row of whoever asks for a link for the first time may belong there. So the
/// row is looked for with nothing locked, and deleted by its key.
pub(crate) async fn goes_with<U: AdminUser>(event: Event<Deleted<U>>) -> laravel::Result<()> {
    goes(&event.model.auth_id().to_string()).await
}

/// What was written since that transaction first looked at the database goes too: on MySQL and MariaDB it wasn't seen there.
pub(crate) async fn goes_after<U: AdminUser>(event: Event<Deleted<U>>) -> laravel::Result<()> {
    let user = event.model.auth_id().to_string();
    if let Err(error) = goes(&user).await {
        // Nothing fails for it: what the application does after the deletion is still to come.
        tracing::warn!(%user, %error, "Admin: a row about the links of somebody who was deleted may be left");
    }

    Ok(())
}

async fn goes(user: &str) -> laravel::Result<()> {
    if let Some(id) = row(user).use_write_connection().value::<i64>("id").await? {
        db::table(TABLE).filter(col("id").eq(id)).delete().await?;
    }

    Ok(())
}
