//! The Profile screen: a person's own name and password, at `{admin}/profile`.
//!
//! It is a second door to what the Users screen edits, open to everyone who may enter the admin
//! and only onto their own account. It asks everything that screen asks of the same change: a
//! password typed lately, the same fields with the same rules, a form that still shows the
//! account as it is, and a record of what was changed. Of what somebody may do it asks what every change asks: whether
//! they may still enter.
//!
//! It asks one thing more. That screen is a manager's; this one is everyone's, and a new password
//! makes whoever sets it the account's owner for good. So a new password takes the current one,
//! typed on the same form: a session someone else holds, however fresh, is not enough for it.
//!
//! The address is shown and not changed here. It is what the person signs in by, and what an
//! application may take as proof of who they are: someone who may only enter the admin doesn't
//! get to name a new one unproved. A manager changes it on the Users screen.
//!
//! Nothing is read for the page beyond what every admin page reads: the signed-in user is the one the
//! request already carries.

use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, props};
use laravel::prelude::*;

use crate::access::{Access, Room, edited_now, to_the_end};
use crate::behind::one_change;
use crate::confirm::{self, Typed};
use crate::form::{self, Save};
use crate::http::{NOTICE, PAGE_TIME, TOO_MANY, settings};
use crate::new_hash::{self, NewHash};
use crate::registry::Admin;
use crate::resource::{self, Field, FieldKind, Invalid, Notice, Values, fingerprint};
use crate::section::{self, About};
use crate::sign_in::Person;
use crate::user::{AdminUser, UserChanges};
use crate::users;

/// What the page that draws the form is told about it, in the shape a resource's form has.
#[derive(serde::Serialize)]
struct Named {
    slug: &'static str,
    label: &'static str,
    noun: (&'static str, &'static str),
}

const ABOUT: Named = Named {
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
    for field in users::identity_fields(false) {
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
                fields.push(field.optional());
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
    let mut props = props! {
        resource => ABOUT,
        fields => fields,
        values => values,
        id => Some(me.auth_id().to_string()),
        seen => seen,
        // Where the form is saved to, since this one isn't a record on a list.
        action => path,
    };
    if !laravel::resolve::<Admin>().await?.sections().is_empty()
        && let Some(sections) = section::shown(&About::new(Person::of(&me).await?, true), section::at_profile()).await?
    {
        props.insert("sections", sections);
    }

    Ok(inertia::render("Edit", props).into_response())
}

/// What a save found once it had read the account again.
enum Saved<U> {
    Done {
        /// The account as this save wrote it, when it set a new password: read in the same
        /// transaction, with the row still held, for the session to be signed in as.
        with_new_password: Option<U>,
    },
    Stale,
    /// The application keeps this account out of the users the admin changes.
    NotTheAdmins,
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
    let (Some(key), Some(access)) = (users::key::<U>(&me.auth_id().to_string()), Access::of(&request)) else {
        laravel::abort!(403);
    };
    access.answers_within(PAGE_TIME);
    let Ok(sent) = request.parse::<Save>() else {
        return Ok(form::refuse(path, &form::misshapen()).into_response());
    };
    let seen = sent.seen.filter(|seen| !seen.is_empty());
    let fields = fields();
    let mut sent = sent.values.unwrap_or_default();
    // The current password is read as it was typed and held to no rule for new ones: it is only
    // ever compared with the one stored, which an application may have set by rules of its own.
    let current = match sent.remove(CURRENT).flatten().filter(|typed| !typed.is_empty()) {
        Some(typed) => match serde_json::from_str::<String>(&typed) {
            Ok(current) => current,
            Err(_) => {
                let unread = Invalid::field(CURRENT, "Current password can't be read. Type it again.");
                return Ok(form::refuse(path, &unread).into_response());
            }
        },
        None => String::new(),
    };
    let values = match form::clean(&fields, sent, false, Some(&shown(&me)), false) {
        Ok(values) => values,
        Err(invalid) => return Ok(form::refuse(path, &invalid).into_response()),
    };
    let password = match users::password(&values) {
        Ok(password) => password,
        Err(invalid) => return Ok(form::refuse(path, &invalid).into_response()),
    };
    // A new password takes the current one, judged here, before anything is locked. It is a try
    // at the account's password like any other, counted with sign-in's before it is looked at.
    if password.is_some() {
        if current.is_empty() {
            let needed = Invalid::field(CURRENT, "Type your current password to set a new one.");
            return Ok(form::refuse(path, &needed).into_response());
        }
        let refusal =
            match confirm::typed_password(&auth, &crate::http::client(&request), &Password::from(current)).await? {
                Typed::Right => None,
                Typed::Wrong => Some(confirm::WRONG),
                Typed::TooMany => Some(TOO_MANY),
            };
        if let Some(refusal) = refusal {
            return Ok(form::refuse(path, &Invalid::field(CURRENT, refusal)).into_response());
        }
    }

    let actor = me.auth_id().to_string();
    let its_own = move || U::admin_users().filter(U::META.key.eq(key.clone()));
    let own = its_own.clone();
    let is_as_drawn = password.is_some()
        && seen
            .as_ref()
            .is_none_or(|seen| *seen == fingerprint(&resource::shown(&fields, &shown(&me))));
    let saved = to_the_end(Room::Own(access.clone()), |allowed| async move {
        let change = || async {
            // The account as it is now, among the users the admin edits, and held: a manager's
            // change to the same account, on the Users screen, comes before this or after it, each
            // reading what the other wrote. Only this account's row is held, not the lock every
            // change to users and roles takes: someone who may only enter the admin doesn't get to
            // make every manager wait. A session that ended meanwhile, or whose password was
            // reset, is refused there: it must not set the password back, or be signed in again.
            let (user, _) = edited_now::<U>(&access).await?;
            // A form drawn before the account was changed elsewhere would save it as it was. This is
            // the one place that is asked: here the account has just been read, and is held.
            if seen
                .as_ref()
                .is_some_and(|seen| *seen != fingerprint(&resource::shown(&fields, &shown(&user))))
            {
                return Ok(Saved::Stale);
            }
            // The address stays the one that is stored.
            let email = user.admin_email();
            new_hash::is_there::<U>(password.as_ref())?;
            let new_password = password.is_some();
            user.admin_update(UserChanges {
                name: users::name(&values),
                email,
                password: password.clone(),
            })
            .await?;
            // The account as it was just written, read while its row is still held. The session
            // is signed in as this and as nothing read later: a reset that lands after this
            // save must find a session opened by this save's password, and end it.
            let with_new_password = if new_password {
                // The row is held, so it is there. Were it not, the save is taken back: a
                // password set for a session that can't be signed in as its account is no save.
                let Some(written) = own().first().await? else {
                    return Err(laravel::Error::msg(
                        "an account was not there after its own Profile save",
                    ));
                };
                Some(written)
            } else {
                None
            };

            Ok(Saved::Done { with_new_password })
        };
        let mut hash = NewHash::of(password.as_ref(), is_as_drawn && !allowed.had_to_wait());
        let saved = loop {
            if let Some(saved) = hash.at_hand(one_change(&allowed, change)).await? {
                break saved;
            }
        };
        // Said once the change is kept, and by the task that made it: the framework stops a
        // handler when its client leaves, and a change must not be left without its record.
        saved.said(|saved, kept| {
            if let Saved::Done { with_new_password } = saved {
                tracing::info!(
                    user = %actor,
                    password_changed = with_new_password.is_some(),
                    kept,
                    "Admin: a user changed their own profile"
                );
            }
        })
    })
    .await;

    // Whoever isn't among those the admin edits is refused like anybody else, and told so in words.
    let saved = match saved {
        Err(refused) if refused.status() == 403 && !its_own().use_write_connection().exists().await? => {
            Ok(Saved::NotTheAdmins)
        }
        saved => saved,
    };
    let saved = match form::contained(saved)? {
        Ok(saved) => saved,
        Err(invalid) => return Ok(form::refuse(path, &invalid).into_response()),
    };
    let with_new_password = match saved {
        Saved::Done { with_new_password } => with_new_password,
        Saved::Stale => return Ok(form::saved_by_another(&request, "profile", path)?.into_response()),
        Saved::NotTheAdmins => {
            let kept_out = "Your account isn't one this admin changes, so nothing was saved.";
            request.session()?.flash(NOTICE, Notice::error(kept_out));
            return Ok(Redirect::to(path).into_response());
        }
    };
    // A new password ends every session the old one opened, this one among them. The person who
    // just set it stays signed in, in a session opened by the new one. What the session holds
    // stays with it, the time the password was last typed included. The framework's own two-factor
    // sign-in asks them for no code: it was asked for when they came.
    if let Some(written) = with_new_password {
        auth.login(&written).await?;
        // The typed password is kept for an account and its password: it goes on counting for
        // the same person under the password they just set.
        confirm::carried_to(&request, &written)?;
        // And whoever had passed the step after the password has passed it.
        crate::code::carried_to(request.session()?, &written);
    }
    request.session()?.flash(NOTICE, Notice::success("Profile updated."));

    Ok(Redirect::to(path).into_response())
}
