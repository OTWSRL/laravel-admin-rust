//! `admin:first-admin`: the first way into a new site.
//!
//! `admin:install` makes the roles, and the Users screen adds users for someone who is signed
//! in. A new site has no user and nobody signed in, so its first administrator is made here,
//! from the console, by whoever may run the application's commands.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use laravel::config::Section;
use laravel::console::{Command, Console, PromptError, clap};
use laravel::db;
use laravel::model::Model;
use spatie_permission::{Role, Scope};

use crate::access::{lock_management, registrar};
use crate::capability::ADMINISTRATOR;
use crate::form::clean;
use crate::resource::Invalid;
use crate::user::{AdminUser, NewUser};
use crate::users::{email, forget_grants, identity_fields, name, password};

/// What the command is given when nobody is there to ask.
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

/// The three settings, as the command names them.
const NAMES: [&str; 3] = ["ADMIN_FIRST_NAME", "ADMIN_FIRST_EMAIL", "ADMIN_FIRST_PASSWORD"];

const ALREADY: &str = "There is already an administrator. Nothing was changed: add users in the admin.";

const NOT_INSTALLED: &str = "The Administrator role isn't there yet. Run `migrate`, then `admin:install`, then this \
                             again.";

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
}

impl<U: AdminUser> Command for FirstAdmin<U> {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        if !db::default_connection()?.schema().has_table(Role::META.table).await? {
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

        let made = db::transaction(async |_| {
            // Behind the lock every change to users and roles takes: of two runs at the same
            // moment one makes the administrator and the other finds them, and a manager's
            // change at that moment comes before this or after it.
            lock_management().await?;
            match administrators::<U>().await? {
                None => return Err(laravel::Error::msg(NOT_INSTALLED)),
                Some(0) => {}
                Some(_) => return Ok(Made::Already),
            }
            // An address is one user's, however the table spells it and whether or not the
            // admin shows that user. A user who is there is never changed from here.
            let stored: Option<String> = db::table(U::META.table)
                .filter(db::col(U::LOGIN_FIELD).eq(new.email.clone()))
                .value(U::LOGIN_FIELD)
                .await?;
            if stored.is_some() {
                return Ok(Made::Taken);
            }
            let user = U::admin_create(new).await?;
            // As the Users screen adds a user: with the role given here and nothing else.
            forget_grants(&user).await?;
            registrar()
                .await?
                .for_model(&user)?
                .sync_roles(Some(ADMINISTRATOR))
                .await?;

            Ok(Made::Created(user.auth_id().to_string()))
        })
        .await;

        match made {
            Ok(Made::Created(user)) => {
                tracing::info!(user = %user, "Admin: the first administrator was made from the console");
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
            // The users table's own unique index says the same of an address another run, or
            // the application, stored in this moment.
            Err(error) if db::is_unique_violation(&error) => {
                console.error(TAKEN);
                Ok(1)
            }
            Err(error) => Err(error),
        }
    }
}

/// How many users the admin can see hold the Administrator role. `None` when the role isn't
/// there: the installer hasn't run.
async fn administrators<U: AdminUser>() -> laravel::Result<Option<u64>> {
    let registrar = registrar().await?;
    let guard = registrar.config().default_guard.clone();
    let role = Role::query()
        .filter(Role::name.eq(ADMINISTRATOR) & Role::guard_name.eq(guard.as_str()))
        .first()
        .await?;
    if role.is_none() {
        return Ok(None);
    }
    let scope = Scope {
        guard: &guard,
        team: None,
    };
    let holders = registrar
        .query_role(&scope, &[ADMINISTRATOR.into()], false, U::admin_users())
        .await?
        .count()
        .await?;

    Ok(Some(holders))
}

/// The user to make, from the settings and the terminal, held to the rules the Users screen
/// holds a new user to by the functions that screen calls. `None` when there is nobody to
/// make, which has been said.
async fn asked(console: &mut Console) -> laravel::Result<Option<NewUser>> {
    let given = laravel::config().section::<Given>().clone();
    let typed_password = given.password.is_none();
    let mut answers = Vec::new();
    let mut missing = Vec::new();
    for (given, setting, question) in [
        (given.name, NAMES[0], "The administrator's name"),
        (given.email, NAMES[1], "Their email address"),
        (given.password, NAMES[2], "Choose a password"),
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
    if typed_password && &console.password("The same password again").required(true).await? != password_given {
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
    let read = clean(&identity_fields(), sent, true, None, false).and_then(|values| {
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
