//! The Profile screen: a person's own name and password, at `{admin}/profile`.
//!
//! It is a second door to what the Users screen edits, open to everyone who may enter the admin
//! and only onto their own account. It asks everything that screen asks of the same change: a
//! password typed lately, the same fields with the same rules, a form that still shows the
//! account as it is, and a record of what was changed. It never reads a role or a capability.
//!
//! It asks one thing more. That screen is a manager's; this one is everyone's, and a new password
//! makes whoever sets it the account's owner for good. So a new password takes the current one,
//! typed on the same form: a session someone else holds, however fresh, is not enough for it.
//!
//! The address is shown and not changed here. It is what the person signs in by, and what an
//! application may take as proof of who they are: someone who may only enter the admin doesn't
//! get to name a new one unproved. A manager changes it on the Users screen.
//!
//! Nothing is read for it beyond what every admin page reads: the signed-in user is the one the
//! request already carries.

use laravel::auth::Auth;
use laravel::db;
use laravel::hash::Password;
use laravel::inertia::{self, props};
use laravel::prelude::*;

use crate::access::{password_mark, to_the_end};
use crate::confirm::{self, Typed};
use crate::form::{self, Save};
use crate::http::{NOTICE, leave, settings};
use crate::resource::{self, Field, FieldKind, Invalid, Notice, Values, fingerprint};
use crate::user::{AdminUser, UserChanges};
use crate::users;

/// What the page that draws the form is told about it, in the shape a resource's form has.
#[derive(serde::Serialize)]
struct About {
    slug: &'static str,
    label: &'static str,
    noun: (&'static str, &'static str),
}

const ABOUT: About = About {
    slug: "profile",
    label: "Profile",
    noun: ("profile", "profiles"),
};

/// The key of the field for the password the person has now.
const CURRENT: &str = "current_password";

/// The Users screen's own fields for who someone is, with the address shown and never read, and
/// the current password asked for before the new one.
fn fields() -> Vec<Field> {
    let mut fields = Vec::with_capacity(4);
    for field in users::identity_fields() {
        match field.kind {
            FieldKind::Email => fields.push(
                field
                    .disabled()
                    .help("The address you sign in by. An administrator can change it."),
            ),
            FieldKind::Password => {
                fields.push(
                    Field::password(CURRENT, "Current password")
                        .optional()
                        .help("Needed to set a new password."),
                );
                fields.push(field);
            }
            _ => fields.push(field),
        }
    }

    fields
}

/// What the form shows of the account. A save compares it with what its form showed.
fn shown<U: AdminUser>(user: &U) -> Values {
    Values::from([
        ("name".to_owned(), user.admin_name()),
        ("email".to_owned(), user.admin_email()),
    ])
}

/// `GET {admin}/profile`: the form, for someone who typed their password lately.
pub async fn show<U: AdminUser>(request: Request) -> laravel::Result<Response> {
    let path = settings().url("profile");
    if let Some(confirm) = confirm::required(&request, &path)? {
        return Ok(confirm.into_response());
    }
    let me: Option<U> = request.user().await?;
    let Some(me) = me else {
        laravel::abort!(403);
    };
    let fields = fields();
    let values = resource::shown(&fields, &shown(&me));
    // What the form shows, for the save to say what it was looking at.
    let seen = fingerprint(&values);

    Ok(inertia::render(
        "Edit",
        props! {
            resource => ABOUT,
            fields => fields,
            values => values,
            id => Some(me.auth_id().to_string()),
            seen => seen,
            // Where the form is saved to, since this one isn't a record on a list.
            action => path,
        },
    )
    .into_response())
}

/// What a save found once it had read the account again.
enum Saved {
    Done {
        password: bool,
    },
    Stale,
    /// The account's password is no longer the one this request was let in with.
    Evicted,
}

/// `PUT {admin}/profile`: saves the person's own name and password.
pub async fn update<U: AdminUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let path = settings().url("profile");
    if let Some(confirm) = confirm::required(&request, &path)? {
        return Ok(confirm.into_response());
    }
    let Some(me) = auth.user().await? else {
        laravel::abort!(403);
    };
    let Some(key) = users::key::<U>(&me.auth_id().to_string()) else {
        laravel::abort!(403);
    };
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(form::refuse(path, &form::misshapen()).into_response());
    };
    let seen = sent.seen.filter(|seen| !seen.is_empty());
    let fields = fields();
    let values = match form::clean(&fields, sent.values.unwrap_or_default(), false, Some(&shown(&me))) {
        Ok(values) => values,
        Err(invalid) => return Ok(form::refuse(path, &invalid).into_response()),
    };
    let password = match users::password(&values) {
        Ok(password) => password,
        Err(invalid) => return Ok(form::refuse(path, &invalid).into_response()),
    };
    // A new password takes the current one, judged here, before anything is locked: a wrong one
    // is counted with the wrong ones typed at the confirmation, and ends the session as there.
    if password.is_some() {
        let current = values.get(CURRENT).map(String::as_str).unwrap_or_default();
        if current.is_empty() {
            let needed = Invalid::field(CURRENT, "Type your current password to set a new one.");
            return Ok(form::refuse(path, &needed).into_response());
        }
        match confirm::typed_password(&auth, &Password::from(current)).await? {
            Typed::Right => {}
            Typed::Wrong => {
                return Ok(form::refuse(path, &Invalid::field(CURRENT, confirm::WRONG)).into_response());
            }
            Typed::OneTooMany => {
                auth.logout().await?;
                inertia::clear_history()?;
                return leave(&settings().sign_in());
            }
        }
    }

    let id = me.auth_id().to_string();
    let actor = id.clone();
    let saved = to_the_end(async move {
        let saved = db::transaction(async |_| {
            // The account as it is now, among the users the admin edits, and held: a manager's
            // change to the same account, on the Users screen, comes before this or after it, each
            // reading what the other wrote. Only this account's row is held, not the lock every
            // change to users and roles takes: someone who may only enter the admin doesn't get to
            // make every manager wait.
            let own = U::admin_users().filter(U::META.key.eq(key)).lock_for_update();
            let Some(user) = own.first().await? else {
                laravel::abort!(403);
            };
            // A password reset is how a session is taken from whoever holds it. A save that was let
            // in before the reset and reads the account after it comes from such a session, and
            // must not set the password back.
            if password_mark(&user) != password_mark(&me) {
                return Ok(Saved::Evicted);
            }
            // A form drawn before the account was changed elsewhere would save it as it was. This is
            // the one place that is asked: here the account has just been read, and is held.
            if seen
                .as_ref()
                .is_some_and(|seen| *seen != fingerprint(&resource::shown(&fields, &shown(&user))))
            {
                return Ok(Saved::Stale);
            }
            let done = Saved::Done {
                password: password.is_some(),
            };
            // The address stays the one that is stored.
            let email = user.admin_email();
            user.admin_update(UserChanges {
                name: users::name(&values),
                email,
                password: password.clone(),
            })
            .await?;

            Ok(done)
        })
        .await?;
        // Said once the change is kept, and by the task that made it: the framework stops a
        // handler when its client leaves, and a change must not be left without its record.
        if let Saved::Done { password } = &saved {
            tracing::info!(user = %actor, password_changed = *password, "Admin: a user changed their own profile");
        }

        Ok(saved)
    })
    .await?;

    let password_changed = match saved {
        Saved::Done { password } => password,
        Saved::Stale => return Ok(form::changed_since(&request, "Profile", path)?.into_response()),
        Saved::Evicted => laravel::abort!(403),
    };
    if password_changed {
        // A new password ends every session the old one opened, this one among them. The person
        // who just set it stays signed in, in a session opened by the new one.
        let user = match users::key::<U>(&id) {
            Some(key) => U::admin_users().filter(U::META.key.eq(key)).first().await?,
            None => None,
        };
        let Some(user) = user else {
            laravel::abort!(403);
        };
        // What the session holds stays with it, the time the password was last typed included.
        auth.login(&user).await?;
    }
    request.session()?.flash(NOTICE, Notice::success("Profile updated."));

    Ok(Redirect::to(path).into_response())
}
