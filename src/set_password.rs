//! `admin:new-password`: a new password for somebody who forgot theirs, set from the console.
//!
//! Whoever forgot theirs has a link mailed to them, or somebody who manages users sets a new one on
//! the Users screen. On a site that sends no email, with one administrator, there is neither: then it
//! is set here, by whoever may run the application's commands.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use laravel::config::Section;
use laravel::console::{Command, Console, PromptError, clap};
use laravel::db;
use laravel::hash::Password;

use crate::access::{Allowed, Hold, everyone, users_table};
use crate::behind::one_change;
use crate::by_mail;
use crate::first_admin::{Address, given};
use crate::form::{clean, only_plain};
use crate::http::enters;
use crate::new_hash::{self, NewHash};
use crate::quiet::Quiet;
use crate::registry::Admin;
use crate::unmade::Unmade;
use crate::user::{AdminUser, IntegerKey, UserChanges};
use crate::users::{identity_fields, password};

/// What the command is given where nobody is there to ask, and the process's own environment
/// doesn't have it: see [`given`].
///
/// It has no `Debug`, and nothing reads it but the command.
#[derive(Clone, Section)]
pub(crate) struct Given {
    #[env("ADMIN_NEW_PASSWORD")]
    password: Option<String>,
}

const SETTING: &str = "ADMIN_NEW_PASSWORD";

const NOT_MIGRATED: &str = "The admin's own table isn't there. Run `migrate`, then this again. Nothing was changed.";

const NOBODY: &str = "Nobody has that id or signs in with that. Nothing was changed.";

const CHANGED_MEANWHILE: &str = "Who that is has changed since you began: the user was deleted, say, or signs in with something else now. \
                                 Nothing was changed.";

const HELD_UP: &str = "Nothing was changed: something else was using the user's account, or the database took too long. Run \
                       this again.";

const NOT_KNOWN: &str = "The database didn't say whether the new password was kept. Run this again: it does no harm to set it \
                         twice.";

/// How many of those with one address are named.
const NAMED: u64 = 10;

/// Set a new password for one user.
///
/// It is for somebody who can't sign in, on a site that can't mail them a link and has nobody else who
/// manages users. On a terminal it asks for the password twice and doesn't show it. Where there is no
/// terminal it reads ADMIN_NEW_PASSWORD.
///
/// The password is held to the rule of the Users screen. It is never made up, never taken as an
/// argument (a command line is read by every process on the machine and kept in shell histories), and
/// never printed or logged.
///
/// It does what a new password on the Users screen does: every browser that is signed in as them, or
/// remembers them, is signed out, and a link to set a new password that was mailed to them no longer
/// works. A second step after the password goes on.
#[derive(clap::Parser)]
#[command(name = "admin:new-password")]
pub(crate) struct NewPassword<U: AdminUser> {
    #[command(flatten)]
    told: Told,
    #[arg(skip)]
    user: PhantomData<U>,
}

/// Whose password the command is told to set.
#[derive(clap::Args)]
struct Told {
    /// What they sign in with, their email address say, or their id in the users table.
    person: String,
    /// Take the number for an id alone, where somebody else signs in with it.
    #[arg(long)]
    id: bool,
}

/// Whom the command was told of.
enum Whose<K> {
    One(K),
    Nobody,
    /// What was typed isn't stored like that, and the database reads what this one signs in with as the same.
    ReadAs(K),
    Several(Vec<K>),
    /// The first one's id is what the others sign in with.
    Either(K, Vec<K>),
}

impl<U: AdminUser> Command for NewPassword<U> {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        if let Some(why) = laravel::resolve::<Admin>().await?.why_users_are_elsewhere() {
            console.error(format!("Nothing was changed. {why}"));
            return Ok(1);
        }
        if !db::default_connection()?.schema().has_table(by_mail::TABLE).await? {
            console.error(NOT_MIGRATED);
            return Ok(1);
        }
        // Before a password is asked for: none is typed for nothing.
        let key = match whose::<U>(&self.told).await? {
            Whose::One(key) => key,
            other => {
                console.error(why_nobody::<U>(other).await?);
                return Ok(1);
            }
        };
        // Whoever types sees whose it will be: an id that was mistyped is somebody else's.
        let question = match signs_in_with::<U>(&key).await? {
            Some(name) => format!("Choose a new password for {name} (user {key})"),
            None => format!("Choose a new password for the user {key}"),
        };
        let Some(password) = asked(console, question).await? else {
            return Ok(1);
        };

        match set::<U>(&self.told, &key, &password).await {
            Ok(true) => {}
            Ok(false) => {
                console.error(CHANGED_MEANWHILE);
                return Ok(1);
            }
            Err(error) => {
                let Some(why) = Unmade::of(&error) else {
                    return Err(error);
                };
                tracing::warn!(user = %key, %error, "Admin: a new password from the console wasn't set, or isn't known to be");
                console.error(if why == Unmade::NotKnown { NOT_KNOWN } else { HELD_UP });
                return Ok(1);
            }
        }
        console.success(format!(
            "The user {key} has the new password. Every browser that was signed in as them is signed out."
        ));
        what_it_leaves::<U>(&key, console).await;

        Ok(0)
    }
}

/// Why no password is set where not one user is meant, and what to run in the place of this.
async fn why_nobody<U: AdminUser>(whose: Whose<U::Key>) -> laravel::Result<String> {
    let ids = |keys: &[U::Key]| keys.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");

    Ok(match whose {
        Whose::One(_) | Whose::Nobody => NOBODY.to_owned(),
        Whose::ReadAs(key) => format!(
            "Nobody signs in with that as it is written here. The database reads what the user {key} signs in with as the \
             same. If you mean them, run this again with --id {key}. Nothing was changed."
        ),
        Whose::Several(keys) => format!(
            "More than one user signs in with that: {}. Run this again with --id and the id of the one you mean. Nothing \
             was changed.",
            ids(&keys)
        ),
        Whose::Either(key, others) => {
            let name = signs_in_with::<U>(&key).await?;
            format!(
                "{key} is the id of the user who signs in with {}, and what another signs in with, whose id is {others}. \
                 Run this again with --id and the id of the one you mean: {key} for the first, {others} for the other. \
                 Nothing was changed.",
                name.as_deref().unwrap_or("nothing"),
                others = ids(&others),
            )
        }
    })
}

/// What the user with this key signs in with, for a line on a terminal: without what would move its cursor or turn its text
/// round, which an application may have stored.
async fn signs_in_with<U: AdminUser>(key: &U::Key) -> laravel::Result<Option<String>> {
    let theirs = users_table::<U>()?.filter(U::META.key.eq(key.clone()));
    let name: Option<String> = theirs.use_write_connection().value(U::LOGIN_FIELD).await?;

    Ok(name.map(|name| only_plain(&name)))
}

/// Sets the password of the user with this key, who is still the one that `told` names. `false` when they
/// aren't any more, and then nothing is changed.
async fn set<U: AdminUser>(told: &Told, key: &U::Key, password: &Password) -> laravel::Result<bool> {
    let allowed = Allowed::default();
    let change = || async {
        // Held first, and then all of it is asked: whatever changed them while the password was typed, or
        // while this waited, comes before it.
        let theirs = Hold::AsItIs.on(everyone::<U>()?.filter(U::META.key.eq(key.clone())));
        let Some(user) = theirs.first::<U>().await? else {
            return Ok(false);
        };
        if !matches!(whose::<U>(told).await?, Whose::One(now) if now.to_string() == key.to_string()) {
            return Ok(false);
        }
        new_hash::is_there::<U>(Some(password))?;
        let id = user.auth_id().to_string();
        let (name, email) = (user.admin_name(), user.admin_email());
        user.admin_update(UserChanges {
            name,
            email,
            password: Some(password.clone()),
        })
        .await?;
        // Whatever set the last one, this one came by no mail.
        by_mail::forget(&id).await?;

        Ok(true)
    };
    let mut hash = NewHash::of(Some(password), true);
    let set = loop {
        if let Some(set) = hash.at_hand(one_change(&allowed, change)).await? {
            break set;
        }
    };

    set.said(|set, kept| {
        if *set {
            tracing::info!(user = %key, kept, "Admin: a user's new password was set from the console");
        }
    })
}

/// Says what may still stand between them and the admin, now that the password is set.
async fn what_it_leaves<U: AdminUser>(key: &U::Key, console: &mut Console) {
    let id = key.to_string();
    let read = async {
        let step = laravel::resolve::<Admin>().await?.step();
        let user = everyone::<U>()?
            .filter(U::META.key.eq(key.clone()))
            .use_write_connection()
            .first::<U>()
            .await?
            .ok_or_else(|| laravel::Error::msg("the user is gone"))?;
        let enters = enters(&user).await?;

        Ok::<_, laravel::Error>((step, user.two_factor().is_some(), enters))
    };
    let (step, has_two_factor, enters) = match read.await {
        Ok(read) => read,
        Err(error) => {
            tracing::warn!(user = %id, %error, "Admin: what somebody may do can't be read, after their new password was set");
            console.warn("Whether they may open the admin can't be read, and the application's log says why.");
            return;
        }
    };
    if let Some(step) = step {
        let ends = step.reset_command().map(|command| {
            format!(
                " If they can't get one any more, `{command} {id}` takes away what they set up. Make sure first that it is \
                 them who asks."
            )
        });
        console.info(format!(
            "A step after the password stays as it is: if they had to type a code, they still have to.{}",
            ends.unwrap_or_default()
        ));
    }
    if has_two_factor {
        console.info("They have set up the application's own two-factor sign-in, and are still asked for its code.");
    }
    if !enters {
        console.warn(format!(
            "They can't open the admin with it: no role of theirs lets them in, or the application turns them away. \
             Somebody who manages users gives them a role on the Users screen. Where there is nobody, \
             `permission:assign-role administrator {id}` makes them an administrator."
        ));
    }
}

/// The user that `told` names: by their id, or by what they sign in with, in whatever plain capitals.
/// Whether or not the admin shows them: whom the application leaves out there signs in too.
///
/// Digits may be both, where people sign in with a number: one user's id, and what another signs in with. That is
/// nobody's until it is said which. Of the one whose own id it is, it says enough.
async fn whose<U: AdminUser>(told: &Told) -> laravel::Result<Whose<U::Key>> {
    let person = told.person.trim();
    let users = || Ok::<_, laravel::Error>(everyone::<U>()?.use_write_connection().order_by(U::META.key.asc()));
    let keys = |found: Vec<U>| {
        found
            .iter()
            .map(|user| U::META.key.get(user).clone())
            .collect::<Vec<_>>()
    };
    let has_id = match <U::Key as IntegerKey>::spelled(person) {
        Some(key) => keys(users()?.filter(U::META.key.eq(key)).get::<U>().await?).pop(),
        None => None,
    };
    if told.id {
        return Ok(has_id.map_or(Whose::Nobody, Whose::One));
    }
    // It is in no address, and PostgreSQL refuses a statement that has one.
    if person.contains('\0') {
        return Ok(Whose::Nobody);
    }
    let Address { written, read } = Address::of::<U>(person)?;
    let mut found = keys(users()?.filter(written.clone() | read).limit(NAMED).get::<U>().await?);
    if let Some(key) = has_id {
        let is_both = found.iter().any(|one| one.to_string() == key.to_string());

        return Ok(if found.is_empty() || is_both {
            Whose::One(key)
        } else {
            Whose::Either(key, found)
        });
    }
    if found.len() > 1 {
        return Ok(Whose::Several(found));
    }
    let Some(key) = found.pop() else {
        return Ok(Whose::Nobody);
    };
    // What a column reads as the same (an accent, a space at the end) may be somebody else's address.
    let is_theirs = users()?.filter(written & U::META.key.eq(key.clone())).exists().await?;

    Ok(if is_theirs { Whose::One(key) } else { Whose::ReadAs(key) })
}

/// The new password, held to the rule of the Users screen. `None` when there is none to set, which has
/// been said. The `question` is for a terminal alone, which is why it may say who somebody is.
async fn asked(console: &mut Console, question: String) -> laravel::Result<Option<Password>> {
    let quiet = Quiet::begins(console)?;
    let typed = match console.password(question).required(true).await {
        Ok(typed) => {
            let again = console.password("The same password again").required(true).await?;
            drop(quiet);
            if again != typed {
                console.error("The two passwords differ. Nothing was changed.");
                return Ok(None);
            }
            typed
        }
        // Read only here. On a terminal a setting that was left behind would become somebody's password unseen.
        Err(PromptError::NonInteractive(_)) => {
            match given(SETTING, laravel::config().section::<Given>().password.clone()) {
                Ok(Some(password)) => password,
                Ok(None) => {
                    console.error(format!(
                        "There is no terminal to ask on, and {SETTING} is not set. Nothing was changed."
                    ));
                    return Ok(None);
                }
                Err(message) => {
                    console.error(format!("{message} Nothing was changed."));
                    return Ok(None);
                }
            }
        }
        Err(other) => return Err(other.into()),
    };

    // The form's own reading of the field. The page sends a password as a JSON string, so that the
    // framework's trimming leaves it alone, and so does this.
    let field: Vec<_> = identity_fields(false)
        .into_iter()
        .filter(|field| field.key == "password")
        .collect();
    let sent = BTreeMap::from([(
        "password".to_owned(),
        Some(serde_json::Value::from(typed.as_str()).to_string()),
    )]);
    let refused = match clean(&field, sent, true, None, false).and_then(|values| password(&values)) {
        Ok(Some(password)) => return Ok(Some(password)),
        Ok(None) => vec!["Type a new password.".to_owned()],
        // The messages name the field and never what was typed into it.
        Err(invalid) => invalid.0.into_values().collect(),
    };
    for message in refused {
        console.error(message);
    }
    console.error("Nothing was changed.");

    Ok(None)
}
