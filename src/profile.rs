//! The Profile screen: a person's own name and password, at `{admin}/profile`.
//!
//! It is a second door to what the Users screen edits, open to everyone who may enter the admin
//! and only onto their own account. It asks everything that screen asks of the same change: a
//! password typed lately, the same fields with the same rules, the same lock, a form that still
//! shows the account as it is, and a record of what was changed. It never reads a role or a
//! capability.
//!
//! The address is shown and not changed here. It is what the person signs in by, and what an
//! application may take as proof of who they are: someone who may only enter the admin doesn't
//! get to name a new one unproved. A manager changes it on the Users screen.
//!
//! Nothing is read for it beyond what every admin page reads: the signed-in user is the one the
//! request already carries.

use laravel::auth::Auth;
use laravel::db;
use laravel::inertia::{self, props};
use laravel::prelude::*;

use crate::access::lock_management;
use crate::confirm;
use crate::form::{self, Save};
use crate::http::{NOTICE, settings};
use crate::resource::{Field, FieldKind, Notice, Values, fingerprint};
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

/// The Users screen's own fields for who someone is, with the address shown and never read.
fn fields() -> Vec<Field> {
    users::identity_fields()
        .into_iter()
        .map(|field| match field.kind {
            FieldKind::Email => field
                .disabled()
                .help("The address you sign in by. An administrator can change it."),
            _ => field,
        })
        .collect()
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
    let found = shown(&me);
    let values: Values = fields
        .iter()
        .map(|field| {
            let value = match field.kind {
                FieldKind::Password => String::new(),
                _ => found.get(&field.key).cloned().unwrap_or_default(),
            };
            (field.key.clone(), value)
        })
        .collect();

    Ok(inertia::render(
        "Edit",
        props! {
            resource => ABOUT,
            fields => fields,
            values => values,
            id => Some(me.auth_id().to_string()),
            seen => fingerprint(&found),
            // Where the form is saved to, since this one isn't a record on a list.
            action => path,
        },
    )
    .into_response())
}

/// What a save found once it had read the account again.
enum Saved {
    Done { password: bool },
    Stale,
}

/// `PUT {admin}/profile`: saves the person's own name, address and password.
pub async fn update<U: AdminUser>(auth: Auth<U>, request: Request) -> laravel::Result<Redirect> {
    let path = settings().url("profile");
    if let Some(confirm) = confirm::required(&request, &path)? {
        return Ok(confirm);
    }
    let Some(me) = auth.user().await? else {
        laravel::abort!(403);
    };
    let Some(key) = users::key::<U>(&me.auth_id().to_string()) else {
        laravel::abort!(403);
    };
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(form::refuse(path, &form::misshapen()));
    };
    let seen = sent.seen.filter(|seen| !seen.is_empty());
    let fields = fields();
    let values = match form::clean(&fields, sent.values.unwrap_or_default(), false, Some(&shown(&me))) {
        Ok(values) => values,
        Err(invalid) => return Ok(form::refuse(path, &invalid)),
    };
    let password = match users::password(&values) {
        Ok(password) => password,
        Err(invalid) => return Ok(form::refuse(path, &invalid)),
    };

    let saved = db::transaction(async |_| {
        // The lock every change to a user takes, so that this one and a manager's change to the
        // same account come one after the other, each reading what the other wrote.
        lock_management().await?;
        // The account as it is now, among the users the admin edits.
        let Some(user) = U::admin_users().filter(U::META.key.eq(key)).first().await? else {
            laravel::abort!(403);
        };
        // A form drawn before the account was changed elsewhere would save it as it was. This is
        // the one place that is asked: here the account has just been read, behind the lock.
        if seen.as_ref().is_some_and(|seen| *seen != fingerprint(&shown(&user))) {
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

    let password_changed = match saved {
        Saved::Done { password } => password,
        Saved::Stale => return form::changed_since(&request, "Profile", path),
    };
    let id = me.auth_id().to_string();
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
    // Said once the change is kept.
    tracing::info!(user = %id, password_changed, "Admin: a user changed their own profile");
    request.session()?.flash(NOTICE, Notice::success("Profile updated."));

    Ok(Redirect::to(path))
}
