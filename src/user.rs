//! What the admin asks of the application's user type.

use std::future::Future;

use laravel::auth::Authenticatable;
use laravel::db::{Builder, Condition, Order};
use laravel::hash::{Password, PasswordHash};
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
    /// The password to sign in with. Laravel hashes it when it is stored in a `PasswordHash`:
    /// [`password_hash`](Self::password_hash) has that done before the change begins.
    pub password: Password,
}

impl NewUser {
    /// The hash of the password, to store in a `PasswordHash`. Where [`AdminUser::HASHES_FIRST`] is `true` the admin has made
    /// it by then, and otherwise it is made here.
    ///
    /// # Errors
    ///
    /// Fails as [`laravel::hash::make`] does.
    pub async fn password_hash(&self) -> laravel::Result<PasswordHash> {
        crate::new_hash::of(&self.password).await
    }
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

impl UserChanges {
    /// The hash of the new password, as [`NewUser::password_hash`] gives it, or `None` where there is no new one.
    ///
    /// # Errors
    ///
    /// Fails as [`laravel::hash::make`] does.
    pub async fn password_hash(&self) -> laravel::Result<Option<PasswordHash>> {
        match &self.password {
            Some(password) => crate::new_hash::of(password).await.map(Some),
            None => Ok(None),
        }
    }
}

/// Somebody who manages users gave another person a new email address on the Users screen. It is an
/// event for packages, dispatched inside the change: a listener registered with
/// `app.events().listen_at_dispatch(..)` writes with it or not at all.
///
/// It says what the framework's own `Updated<U>` can't, which tells of every change through the model:
/// that a manager did it, and not the person themselves or somebody who has their password. A change of
/// the manager's own address isn't one.
#[derive(Debug, Clone)]
pub struct EmailChangedByManager<U> {
    /// The person, as they were before.
    pub user: U,
    /// The address they have now.
    pub email: String,
    /// The manager's id.
    pub by: String,
}

mod sealed {
    pub trait Sealed {}
}

/// A whole number that is a user's key: `i16`, `i32`, `i64`, `u16`, `u32` or `u64`, the integer
/// keys the framework's models have. Nothing else can be one.
///
/// Spatie's tables keep a user's key as a number, and a key is written as text on its way
/// there: in the session, in an address, in the page's data. A key that is text of the
/// application's own making has spellings that read as someone else's number, `07` and `+7` for
/// the user `7`, and would hold that user's roles. So the admin takes no such user type: an
/// application whose users have a text key, a UUID or a ULID does not compile with it.
#[diagnostic::on_unimplemented(
    message = "the admin needs a user model whose key is an integer, and `{Self}` isn't one",
    note = "Spatie's tables keep a user's key as a number: a text key that reads as another user's number would hold that user's roles"
)]
pub trait IntegerKey: sealed::Sealed + ToString + std::str::FromStr + Send + Sync + 'static {
    /// The key that `text` is the spelling of: the digits the number is written with, and
    /// nothing else. `7` is one; `07`, `+7`, `0x7` and `7.0` are nobody's key, and so is ` 7`
    /// handed to this function as it is.
    ///
    /// White space is not something a door gets to hand it, though: the framework takes white
    /// space off the ends of every value of a request before the admin reads one, so ` 7` in a
    /// form or in a JSON body arrives as `7` and is user `7`'s key. With an integer key that
    /// names nobody else.
    #[must_use]
    fn spelled(text: &str) -> Option<Self> {
        let key: Self = text.parse().ok()?;

        (key.to_string() == text).then_some(key)
    }
}

macro_rules! integer_keys {
    ($($key:ty),*) => { $(
        impl sealed::Sealed for $key {}
        impl IntegerKey for $key {}
    )* };
}

integer_keys!(i16, i32, i64, u16, u32, u64);

/// Whether the id a session carries for `user` is the user's own key.
///
/// The admin reads a person's row by key from the id they are signed in under, and Spatie keeps
/// what they hold under that id. A user model may name another column as that id
/// (`#[auth(id)]`), and where it holds another number, one user's id is another user's key: the
/// row read for them would be somebody else's. Nothing in a type says the two are one column,
/// so it is asked of each user, where the admin first learns who someone is.
pub(crate) fn carries_own_key<U: AdminUser>(user: &U) -> bool {
    user.auth_id().to_string() == U::META.key.get(user).to_string()
}

/// What is said of a user whose id is not their key.
pub(crate) const NOT_KEYED: &str = "the admin needs the id a user is signed in under to be the user model's key, and \
                                    this user's is another number: `#[auth(id)]` names a column that isn't the key";

/// The application's user model, as the admin sees it.
///
/// What a user may do is not asked here: it comes from the roles and permissions Spatie holds
/// for them. Spatie's own tables keep a user's key as a number, so the key must be an integer
/// ([`IntegerKey`]): a model with any other key is refused when the application is compiled.
/// This model, with a number for its key, is one the admin takes:
///
/// ```
/// use laravel::auth::{Authenticatable, RememberToken};
/// use laravel::hash::PasswordHash;
/// use laravel::model::model;
///
/// #[model]
/// #[derive(Authenticatable)]
/// pub struct User {
///     pub id: i64,
///     pub name: String,
///     pub email: String,
///     #[serde(skip)]
///     pub password: PasswordHash,
///     #[serde(skip)]
///     pub remember_token: Option<RememberToken>,
/// }
/// // … and `impl AdminUser for User`, as below.
/// # use laravel::db::Builder;
/// # use laravel::model::{create, update};
/// # use otwdesign_admin::{AdminUser, NewUser, UserChanges};
/// # impl AdminUser for User {
/// #     fn admin_name(&self) -> String { self.name.clone() }
/// #     fn admin_email(&self) -> String { self.email.clone() }
/// #     fn admin_users() -> Builder<Self> { Self::query() }
/// #     async fn admin_create(new: NewUser) -> laravel::Result<Self> {
/// #         create!(User { name: new.name, email: new.email, password: new.password }).await
/// #     }
/// #     async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
/// #         update!(self { name: changes.name, email: changes.email }).await
/// #     }
/// #     async fn admin_delete(self) -> laravel::Result<()> { self.delete().await }
/// # }
/// ```
///
/// The same model with text for its key, which gives each new user a key of its own making, is
/// not:
///
/// ```compile_fail
/// use laravel::auth::{Authenticatable, RememberToken};
/// use laravel::hash::PasswordHash;
/// use laravel::model::model;
///
/// #[model]
/// #[derive(Authenticatable)]
/// pub struct User {
///     pub id: String,
///     pub name: String,
///     pub email: String,
///     #[serde(skip)]
///     pub password: PasswordHash,
///     #[serde(skip)]
///     pub remember_token: Option<RememberToken>,
/// }
/// // … and `impl AdminUser for User`, as below.
/// # use laravel::db::Builder;
/// # use laravel::model::{create, update};
/// # use otwdesign_admin::{AdminUser, NewUser, UserChanges};
/// # impl AdminUser for User {
/// #     fn admin_name(&self) -> String { self.name.clone() }
/// #     fn admin_email(&self) -> String { self.email.clone() }
/// #     fn admin_users() -> Builder<Self> { Self::query() }
/// #     async fn admin_create(new: NewUser) -> laravel::Result<Self> {
/// #         create!(User { id: new.email.clone(), name: new.name, email: new.email, password: new.password }).await
/// #     }
/// #     async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
/// #         update!(self { name: changes.name, email: changes.email }).await
/// #     }
/// #     async fn admin_delete(self) -> laravel::Result<()> { self.delete().await }
/// # }
/// ```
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
///     const HASHES_FIRST: bool = true;
///
///     async fn admin_create(new: NewUser) -> laravel::Result<Self> {
///         let password = new.password_hash().await?;
///         create!(User { name: new.name, email: new.email, password: password }).await
///     }
///
///     async fn admin_update(mut self, changes: UserChanges) -> laravel::Result<()> {
///         let password = changes.password_hash().await?;
///         update!(self { name: changes.name, email: changes.email }).await?;
///         if let Some(password) = password {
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
pub trait AdminUser: Authenticatable<Id: IntegerKey> + Model<Key: IntegerKey> + Send + Sync + 'static {
    /// Whether [`admin_create`](Self::admin_create) and [`admin_update`](Self::admin_update) take a new password as the hash
    /// that [`NewUser::password_hash`] and [`UserChanges::password_hash`] give. The admin then makes it before the change
    /// begins. A hash takes a good part of a second, and several in a build that isn't optimised; a change has five, and other
    /// changes wait for it.
    ///
    /// `false` where nothing is said: the hash is made as your code stores the password. With `true` and code that stores
    /// `password` itself there would be two.
    const HASHES_FIRST: bool = false;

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

/// Tells the admin about a user model of the usual shape, in one line: a `name`, an `email` and
/// a `PasswordHash` `password`.
///
/// ```ignore
/// otwdesign_admin::admin_user!(User);
/// ```
///
/// The Users screen then lists every user, searches by name and email, and sorts by either. A
/// model with other fields that a new user must start with names them:
///
/// ```ignore
/// otwdesign_admin::admin_user!(Account, new { staff: false, plan: Plan::Free });
/// ```
///
/// A model shaped otherwise, or one whose users are not all the admin's to show, implements
/// [`AdminUser`] itself.
#[macro_export]
macro_rules! admin_user {
    ($user:ident) => {
        $crate::admin_user!($user, new {});
    };
    ($user:ident, new { $($field:ident: $value:expr),* $(,)? }) => {
        impl $crate::AdminUser for $user {
            fn admin_name(&self) -> ::std::string::String {
                ::std::clone::Clone::clone(&self.name)
            }

            fn admin_email(&self) -> ::std::string::String {
                ::std::clone::Clone::clone(&self.email)
            }

            fn admin_users() -> $crate::__laravel::db::Builder<Self> {
                Self::query()
            }

            const HASHES_FIRST: bool = true;

            async fn admin_create(new: $crate::NewUser) -> $crate::__laravel::Result<Self> {
                let password = new.password_hash().await?;
                $crate::__laravel::model::create!($user {
                    name: new.name,
                    email: new.email,
                    password: password,
                    $($field: $value,)*
                })
                .await
            }

            async fn admin_update(mut self, changes: $crate::UserChanges) -> $crate::__laravel::Result<()> {
                let password = changes.password_hash().await?;
                $crate::__laravel::model::update!(self {
                    name: changes.name,
                    email: changes.email
                })
                .await?;
                if let ::std::option::Option::Some(password) = password {
                    $crate::__laravel::model::update!(self { password: password }).await?;
                }

                ::std::result::Result::Ok(())
            }

            async fn admin_delete(self) -> $crate::__laravel::Result<()> {
                self.delete().await
            }

            fn admin_search(search: &str) -> ::std::option::Option<$crate::__laravel::db::Condition> {
                ::std::option::Option::Some(Self::name.contains(search) | Self::email.contains(search))
            }

            fn admin_order(
                column: $crate::UserColumn,
                descending: bool,
            ) -> ::std::option::Option<$crate::__laravel::db::Order> {
                ::std::option::Option::Some(match (column, descending) {
                    ($crate::UserColumn::Name, false) => Self::name.asc(),
                    ($crate::UserColumn::Name, true) => Self::name.desc(),
                    ($crate::UserColumn::Email, false) => Self::email.asc(),
                    ($crate::UserColumn::Email, true) => Self::email.desc(),
                })
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::IntegerKey;

    #[test]
    fn a_key_has_one_spelling() {
        assert_eq!(i64::spelled("7"), Some(7));
        assert_eq!(i64::spelled("0"), Some(0));
        assert_eq!(i64::spelled("-7"), Some(-7));
        assert_eq!(u32::spelled("4294967295"), Some(u32::MAX));
        assert_eq!(i64::spelled("9223372036854775807"), Some(i64::MAX));
        for other in [
            "07",
            "+7",
            " 7",
            "7 ",
            "7\n",
            "\t7",
            "7.0",
            "7e0",
            "0x7",
            "-0",
            "00",
            "",
            "-",
            "+",
            "abc",
            "７",
            "9223372036854775808",
            "1_0",
        ] {
            assert_eq!(i64::spelled(other), None, "{other:?}");
        }
        assert_eq!(u16::spelled("-1"), None);
        assert_eq!(u16::spelled("65536"), None);
        assert_eq!(i16::spelled("32768"), None);
    }
}
