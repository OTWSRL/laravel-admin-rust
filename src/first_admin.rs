//! `admin:first-admin`: the first way into a new site.
//!
//! `admin:install` makes the roles, and the Users screen adds users for someone who is signed
//! in. A new site has no user and nobody signed in, so its first administrator is made here,
//! from the console, by whoever may run the application's commands.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use laravel::config::Section;
use laravel::console::{Command, Console, PromptError, clap};
use laravel::db::{self, AssertSqlSafe, Condition, Driver};
use laravel::model::Model;
use spatie_permission::{Role, RoleModel};

use crate::access::{Access, Allowed, registrar};
use crate::behind::{NotKnown, one_after_another};
use crate::capability::ADMINISTRATOR;
use crate::form::clean;
use crate::install::marked;
use crate::new_hash::{self, NewHash};
use crate::quiet::Quiet;
use crate::registry::Admin;
use crate::resource::Invalid;
use crate::user::{AdminUser, NewUser};
use crate::users::{email, forget_grants, identity_fields, name, password};

/// What the command is given when nobody is there to ask, where it isn't in the process's own
/// environment: see [`given`].
///
/// It has no `Debug`, and nothing reads it but the command: no line of a log and no screen can
/// print the password it holds.
#[derive(Clone, Section)]
pub(crate) struct Given {
    #[env("ADMIN_FIRST_NAME")]
    name: Option<String>,
    #[env("ADMIN_FIRST_EMAIL")]
    email: Option<String>,
    #[env("ADMIN_FIRST_PASSWORD")]
    password: Option<String>,
}

/// What `setting` was given as. `Ok(None)` when it wasn't given.
///
/// The process's environment is read as it is, character for character: a password is the
/// person's own, and the framework's reading of a setting is made for settings. It takes a pair
/// of quotes off a value and takes `null` and `empty` for nothing, so through it a password of
/// `"quoted"` would be stored without its quotes and one of `null` would be no password, each
/// with a run that says "created". Where the framework runs a command it has put a `.env`
/// file's values into the process's environment too, as that file's own rules read them.
///
/// Only where the process's environment doesn't have the name is the framework asked: an
/// application started some other way keeps its `.env` to itself.
///
/// # Errors
///
/// What is wrong, when the value isn't text.
pub(crate) fn given(setting: &str, settings: Option<String>) -> Result<Option<String>, String> {
    match std::env::var(setting) {
        Ok(value) => Ok(Some(value).filter(|value| !value.is_empty())),
        Err(std::env::VarError::NotPresent) => Ok(settings),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("{setting} is set to something that isn't text.")),
    }
}

/// The three settings, as the command names them.
const NAMES: [&str; 3] = ["ADMIN_FIRST_NAME", "ADMIN_FIRST_EMAIL", "ADMIN_FIRST_PASSWORD"];

const ALREADY: &str = "There is already an administrator. Nothing was changed: add users in the admin. If nobody who \
                       holds the Administrator role can sign in any more, this command is no way back in: give \
                       the role to another user with `permission:assign-role administrator <the user's id>`, or \
                       set a new password for the holder with `admin:new-password <their email address>`.";

const NOT_INSTALLED: &str = "The admin isn't installed here yet: its Administrator role, or the installer's mark, \
                             isn't there. Run `migrate`, then `admin:install`, then this again.";

/// Said when the user the command made isn't one the application's `admin_users()` shows.
const NOT_SHOWN: &str = "Nothing was created. The application made the user, and its `admin_users()` doesn't show \
                         them: someone the admin doesn't show can't manage users and roles in it. A first \
                         administrator has to be among the users the admin shows: see what the application's \
                         `admin_create` and `admin_users` do.";

/// Said when the user the application made is signed in under an id that isn't their key.
const NOT_KEYED: &str = "Nothing was created. The application made the user, and the id they would be signed in \
                         under is not their key in the users table: the admin reads a person's row by that id, and \
                         would read someone else's. The user model's `#[auth(id)]` has to be its key.";

/// Said when the user the command made holds the Administrator role and still doesn't manage.
const NOT_A_MANAGER: &str = "Nothing was created. With the Administrator role the new user would still not manage \
                             users and roles here: the role doesn't hold what the admin's own does, or the \
                             application's rules turn the user away. Run `admin:install` again and look at the role.";

const NOT_KNOWN: &str = "The database didn't say whether the administrator was made. Run this again: it says so when \
                         there is one, and makes one when there is none.";

const TAKEN: &str = "A user with that email address already exists. Nothing was changed.";

/// Create the first administrator.
///
/// On a terminal it asks for a name, an email address and a password. Where there is no
/// terminal it reads ADMIN_FIRST_NAME, ADMIN_FIRST_EMAIL and ADMIN_FIRST_PASSWORD.
///
/// The password is the person's own: typed here, or set in the environment. It is never made
/// up, never taken as an argument (a command line is read by every process on the machine and
/// kept in shell histories), and never printed or logged.
///
/// Once anyone holds the Administrator role this changes nothing, so it is no way back in for
/// whoever can run a command. It never changes a user who is already there.
#[derive(clap::Parser)]
#[command(name = "admin:first-admin")]
pub(crate) struct FirstAdmin<U: AdminUser> {
    #[arg(skip)]
    user: PhantomData<U>,
}

/// How a run ended, behind the lock.
enum Made {
    /// The user's id.
    Created(String),
    Already,
    Taken,
    /// The user was made and then taken back: why.
    TakenBack(&'static str),
}

/// What ends the transaction so that nothing of it is kept.
#[derive(Debug)]
struct TakenBack(&'static str);

impl std::fmt::Display for TakenBack {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for TakenBack {}

impl<U: AdminUser> Command for FirstAdmin<U> {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        if let Some(why) = laravel::resolve::<Admin>().await?.why_users_are_elsewhere() {
            console.error(format!("Nothing was changed. {why}"));
            return Ok(1);
        }
        // The roles under the admin's names are the admin's own once its installer has left its
        // mark. Until then a role named `administrator` is the application's, holds whatever
        // the application gave it, and is not this command's to hand to anyone.
        if !db::default_connection()?.schema().has_table(Role::META.table).await? || !marked().await? {
            console.error(NOT_INSTALLED);
            return Ok(1);
        }
        // Asked before anyone is asked anything: where there is an administrator, no password
        // is typed for nothing.
        match administrators::<U>().await? {
            None => {
                console.error(NOT_INSTALLED);
                return Ok(1);
            }
            Some(0) => {}
            Some(_) => {
                console.info(ALREADY);
                return Ok(0);
            }
        }
        let Some(new) = asked(console).await? else {
            return Ok(1);
        };

        // Behind the lock every change to users and roles takes: of two runs at the same
        // moment one makes the administrator and the other finds them, and a manager's
        // change at that moment comes before this or after it.
        let allowed = Allowed::default();
        let change = || async {
            match administrators::<U>().await? {
                None => return Err(laravel::Error::msg(NOT_INSTALLED)),
                Some(0) => {}
                Some(_) => return Ok(Made::Already),
            }
            // An address is one user's, in whatever capitals the table has it and whether or not
            // the admin shows that user. A user who is there is never changed from here.
            if address_is_taken::<U>(&new.email).await? {
                return Ok(Made::Taken);
            }
            new_hash::is_there::<U>(Some(&new.password))?;
            let user = U::admin_create(new.clone()).await?;
            // The row read back below is read by key from the new user's id: it has to be theirs.
            if !crate::user::carries_own_key(&user) {
                return Err(TakenBack(NOT_KEYED).into());
            }
            // As the Users screen adds a user: with the role given here and nothing else.
            forget_grants(&user).await?;
            registrar()
                .await?
                .for_model(&user)?
                .sync_roles(Some(ADMINISTRATOR))
                .await?;
            // What was made has to be a way in: a user the admin shows, who manages. An
            // application whose `admin_users()` leaves out the user its `admin_create` makes
            // would otherwise get an administrator who can change nothing, and one more on every
            // run. Read here, behind the lock, and taken back with everything else when not.
            let shown = match crate::users::key::<U>(&user.auth_id().to_string()) {
                Some(key) => U::admin_users().filter(U::META.key.eq(key)).first().await?,
                None => None,
            };
            let Some(shown) = shown else {
                return Err(TakenBack(NOT_SHOWN).into());
            };
            if !Access::for_user(&shown).await?.manages().await? {
                return Err(TakenBack(NOT_A_MANAGER).into());
            }

            Ok(Made::Created(user.auth_id().to_string()))
        };
        let mut hash = NewHash::of(Some(&new.password), false);
        let made = loop {
            if let Some(made) = hash.at_hand(one_after_another(&allowed, change)).await.transpose() {
                break made;
            }
        };
        let made = made.and_then(|made| {
            made.said(|made, kept| {
                if let Made::Created(user) = made {
                    tracing::info!(user = %user, kept, "Admin: the first administrator was made from the console");
                }
            })
        });
        // A user taken back is an outcome, and not a failure of the database's.
        let made = match made {
            Err(error) => match error.downcast_ref::<TakenBack>() {
                Some(taken_back) => Ok(Made::TakenBack(taken_back.0)),
                None => Err(error),
            },
            made => made,
        };

        match made {
            Ok(Made::Created(_)) => {
                console.success("The administrator was created. Sign in at the admin.");
                Ok(0)
            }
            Ok(Made::Already) => {
                console.info(ALREADY);
                Ok(0)
            }
            Ok(Made::Taken) => {
                console.error(TAKEN);
                Ok(1)
            }
            Ok(Made::TakenBack(why)) => {
                console.error(why);
                Ok(1)
            }
            // The users table's own unique index says the same of an address another run, or
            // the application, stored in this moment.
            Err(error) if db::is_unique_violation(&error) => {
                console.error(TAKEN);
                Ok(1)
            }
            Err(error) if error.is::<NotKnown>() => {
                console.error(NOT_KNOWN);
                Ok(1)
            }
            Err(error) => Err(error),
        }
    }
}

/// How many of the application's users hold the Administrator role, whether or not the admin
/// shows them: a holder the admin doesn't show is still a way in. A row left in Spatie's tables
/// by a user who is gone is nobody. `None` when the role isn't there: the installer hasn't run.
///
/// Spatie's own question for this, `query_role`, narrows a query of the application's users
/// that it is handed, and the one query the admin is given is `admin_users()`, which is the
/// narrower view this must not look through. So the same rows of Spatie's table are read here,
/// named by Spatie's own models, for every user there is; a test holds the two counts together.
async fn administrators<U: AdminUser>() -> laravel::Result<Option<u64>> {
    let registrar = registrar().await?;
    let guard = registrar.config().default_guard.clone();
    let role = Role::query()
        .filter(Role::name.eq(ADMINISTRATOR) & Role::guard_name.eq(guard.as_str()))
        .first()
        .await?;
    let Some(role) = role else {
        return Ok(None);
    };
    let holding = db::table(Role::MODEL_ROLES)
        .filter(db::col("model_type").eq(U::META.morph) & db::col(Role::ROLE_PIVOT_KEY).eq(role.id))
        .select([Role::MODEL_MORPH_KEY]);
    let holders = db::table(U::META.table)
        .filter(U::META.key.is_in(holding))
        .count()
        .await?;

    Ok(Some(holders))
}

/// Whether `address` is someone's already. The database is asked, and its answer decides: a row
/// found is an address taken, and the program compares nothing again. A value a column hands back
/// is the column's, padded where the column pads (`char`, `binary`), so a second comparison here
/// would tell apart what the database had found. Either of the two ways in [`Address`] is enough.
///
/// A database that makes more letters small than the plain ones, or whose column reads more
/// addresses as one, finds a row too many, never one too few: the command then stops and changes
/// nothing, which is the safe side of a command that makes an administrator.
async fn address_is_taken<U: AdminUser>(address: &str) -> laravel::Result<bool> {
    let Address { written, read } = Address::of::<U>(address)?;
    let found = db::table(U::META.table).filter(written | read).count().await?;

    Ok(found > 0)
}

/// The two ways in which a stored address is the one asked about. That one is plain ASCII in
/// lowercase, as the Users screen stores one; an application may have stored the same address
/// as someone typed it, in a column of its own choosing. Nothing is read as a pattern.
pub(crate) struct Address {
    /// **A stored address is the one asked about once its plain capitals are made small.** The
    /// making small is spelled out for each database, because a database's own way with capitals
    /// is its locale's, its column's and its server's: under a Turkish rule the small letter of
    /// `I` is the dotless one, so a match that ignores capitals there doesn't find `INFO@…` for
    /// `info@…`, and a column with a binary collation on MySQL or MariaDB tells every capital
    /// apart. So the rule is named in the statement, and nothing is left to a default. PostgreSQL
    /// is told the "C" collation, whose small letters are the plain ones alone, on the column read
    /// as text, which is the column without its padding. MySQL and MariaDB are handed the column
    /// as utf8mb4 text, whatever it is stored as, with the NUL bytes a `binary` column pads with
    /// taken off its end, under `utf8mb4_bin`: naming the character set alone leaves the collation
    /// to the server's default for it, which an operator can set to a Turkish one for a whole
    /// MariaDB server (`character_set_collations`). The value asked about is compared under that
    /// collation too, being the side that names none: no column's collation can clash with it.
    /// Both servers have known that collation for as long as they have known utf8mb4. SQLite's own
    /// `lower` knows the plain letters only.
    pub(crate) written: Condition,
    /// **The column's own comparison reads a stored address as the one asked about.** That
    /// comparison is the application's sign-in's: an address stored with a space after it in a
    /// column that takes no notice of one, or with an accent in a column that ignores accents, is
    /// the same account to whoever signs in, and a second one under it would be a second person at
    /// one address.
    pub(crate) read: Condition,
}

impl Address {
    pub(crate) fn of<U: AdminUser>(address: &str) -> laravel::Result<Self> {
        // The name of a column of the application's own model, which nobody typed. It is written
        // into the statement in the database's own quotes, and only a name made of plain letters,
        // digits and `_` is written at all.
        let column = U::LOGIN_FIELD;
        if column.is_empty() || !column.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
            return Err(laravel::Error::msg(format!(
                "the users' sign-in column is named `{column}`, which a command can't look an address up by. \
                 Nothing was changed."
            )));
        }
        let small = match db::default_connection()?.driver() {
            Driver::Postgres => format!("lower(\"{column}\"::text collate \"C\")"),
            Driver::MySql | Driver::MariaDb => {
                format!(
                    "lower(trim(trailing _utf8mb4 0x00 from convert(`{column}` using utf8mb4)) collate utf8mb4_bin)"
                )
            }
            Driver::Sqlite => format!("lower(\"{column}\")"),
        };

        Ok(Self {
            written: db::Expr::from(db::raw!(AssertSqlSafe(small))).eq(address.to_ascii_lowercase()),
            read: db::col(column).eq(address.to_owned()),
        })
    }
}

/// The user to make, from the settings and the terminal, held to the rules the Users screen
/// holds a new user to by the functions that screen calls. `None` when there is nobody to
/// make, which has been said.
async fn asked(console: &mut Console) -> laravel::Result<Option<NewUser>> {
    let settings = laravel::config().section::<Given>().clone();
    let mut read = Vec::new();
    for (setting, settings) in NAMES
        .into_iter()
        .zip([settings.name, settings.email, settings.password])
    {
        match given(setting, settings) {
            Ok(value) => read.push(value),
            Err(message) => {
                console.error(format!("{message} Nothing was created."));
                return Ok(None);
            }
        }
    }
    let [name_given, email_given, password_given] = <[Option<String>; 3]>::try_from(read).unwrap_or_default();
    let typed_password = password_given.is_none();
    // From the first question on: whoever pastes all the answers at once pastes the password with them.
    let quiet = typed_password.then(|| Quiet::begins(console)).transpose()?;
    let mut answers = Vec::new();
    let mut missing = Vec::new();
    for (given, setting, question) in [
        (name_given, NAMES[0], "The administrator's name"),
        (email_given, NAMES[1], "Their email address"),
        (password_given, NAMES[2], "Choose a password"),
    ] {
        let answer = match given {
            Some(given) => Some(given),
            None => {
                let asked = if setting == NAMES[2] {
                    console.password(question).required(true).await
                } else {
                    console.ask(question).required(true).await
                };
                match asked {
                    Ok(typed) => Some(typed),
                    Err(PromptError::NonInteractive(_)) => None,
                    Err(other) => return Err(other.into()),
                }
            }
        };
        match answer {
            Some(answer) => answers.push(answer),
            None => missing.push(setting),
        }
    }
    let [name_given, email_given, password_given] = answers.as_slice() else {
        console.error(format!(
            "There is no terminal to ask on, and {} {} not set. The command reads {}, {} and {}. Nothing was \
             created.",
            missing.join(" and "),
            if missing.len() == 1 { "is" } else { "are" },
            NAMES[0],
            NAMES[1],
            NAMES[2],
        ));
        return Ok(None);
    };
    let differs =
        typed_password && &console.password("The same password again").required(true).await? != password_given;
    drop(quiet);
    if differs {
        console.error("The two passwords differ. Nothing was created.");
        return Ok(None);
    }

    // The add form's own reading of its three fields. The page sends a password as a JSON
    // string, so that the framework's trimming leaves it alone, and so does this.
    let sent = BTreeMap::from([
        ("name".to_owned(), Some(name_given.clone())),
        ("email".to_owned(), Some(email_given.clone())),
        (
            "password".to_owned(),
            Some(serde_json::Value::from(password_given.as_str()).to_string()),
        ),
    ]);
    let read = clean(&identity_fields(true), sent, true, None, false).and_then(|values| {
        let password = password(&values)?.ok_or_else(|| Invalid::field("password", "Password is required."))?;

        Ok(NewUser {
            name: name(&values),
            email: email(&values)?,
            password,
        })
    });
    match read {
        Ok(new) => Ok(Some(new)),
        Err(invalid) => {
            // The messages name the field and never what was typed into it.
            for message in invalid.0.values() {
                console.error(message);
            }
            console.error("Nothing was created.");
            Ok(None)
        }
    }
}
