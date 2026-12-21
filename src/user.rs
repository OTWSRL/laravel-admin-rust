//! What the admin asks of the application's user type.

use std::future::Future;

use laravel::auth::Authenticatable;
use laravel::db::{Builder, Condition, Order};
use laravel::hash::Password;
use laravel::model::Model;

/// A column of the admin's Users screen that the application can sort by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserColumn {
    /// The user's name, as [`AdminUser::admin_name`] gives it.
    Name,
    /// The user's email address.
    Email,
}

/// A user to add, as filled in on the Users screen. The admin has checked the shape of each
/// value; the email address is in lowercase.
#[derive(Debug, Clone)]
pub struct NewUser {
    /// The user's name.
    pub name: String,
    /// The user's email address.
    pub email: String,
    /// The password to sign in with. Laravel hashes it when it is stored in a `PasswordHash`.
    pub password: Password,
}

/// What an edit of a user sets.
#[derive(Debug, Clone)]
pub struct UserChanges {
    /// The user's name.
    pub name: String,
    /// The user's email address.
    pub email: String,
    /// A new password, or `None` to keep the one the user has.
    pub password: Option<Password>,
}

/// The application's user model, as the admin sees it.
///
/// What a user may do is not asked here: it comes from the roles and permissions Spatie holds
/// for them. Spatie's own tables keep a user's key as a number, so the key must be an integer.
///
/// ```ignore
/// impl AdminUser for User {
///     fn admin_name(&self) -> String {
///         self.name.clone()
///     }
///
///     fn admin_email(&self) -> String {
///         self.email.clone()
///     }
///
///     fn admin_users() -> Builder<Self> {
///         Self::query()
///     }
///
///     async fn admin_create(new: NewUser) -> laravel::Result<Self> {
///         create!(User { name: new.name, email: new.email, password: new.password }).await
///     }
///
///     async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
///         update!(self { name: changes.name, email: changes.email }).await?;
///         if let Some(password) = changes.password {
///             update!(self { password: password }).await?;
///         }
///         Ok(())
///     }
///
///     async fn admin_delete(self) -> laravel::Result<()> {
///         self.delete().await
///     }
/// }
/// ```
pub trait AdminUser: Authenticatable<Id: ToString> + Model + Send + Sync + 'static {
    /// The name the admin shows for this user.
    fn admin_name(&self) -> String;

    /// The email address the admin shows for this user.
    fn admin_email(&self) -> String;

    /// The users the Users screen lists: `Self::query()`, or a narrower query when some users
    /// are not the admin's to show. The admin adds the search, the order and the paging.
    fn admin_users() -> Builder<Self>;

    /// Adds a user. A unique index on the email column is what stops two users sharing an
    /// address: the admin turns that failure into a message beside the field.
    fn admin_create(new: NewUser) -> impl Future<Output = laravel::Result<Self>> + Send;

    /// Saves an edit of this user.
    fn admin_update(self, changes: UserChanges) -> impl Future<Output = laravel::Result<()>> + Send;

    /// Deletes this user. The admin never passes the user who is doing the deleting.
    fn admin_delete(self) -> impl Future<Output = laravel::Result<()>> + Send;

    /// The users whose name or email matches `search`, such as
    /// `Some(Self::name.contains(search) | Self::email.contains(search))`. The Users screen has
    /// a search box when this returns a condition.
    fn admin_search(search: &str) -> Option<Condition> {
        let _ = search;
        None
    }

    /// The order that sorts the Users screen by `column`, such as `Self::name.desc()`. A column
    /// is sortable when this returns an order for it.
    fn admin_order(column: UserColumn, descending: bool) -> Option<Order> {
        let _ = (column, descending);
        None
    }
}
