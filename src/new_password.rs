//! The page behind the link that was mailed: it sets a new password.
//!
//! The link's secret stands behind the `#` of its address, which a browser sends to no server, and
//! so to no log of one and to no other site. The page's script reads it, takes it out of the address
//! and sends it in the body of a request. Opening the page changes nothing: a mail service that opens
//! every link in a mail to look at it uses nothing up.
//!
//! The page is a document of its own and not one of the admin's pages. Those keep the address they
//! were loaded with, all of it, in the browser's history.

use laravel::auth::Auth;
use laravel::auth::events::{LoggedOut, PasswordReset};
use laravel::prelude::*;
use laravel::view::{Html, data, view};
use laravel_http::auth::Provider;
use serde_json::json;

use crate::access::{Hold, Room, answers_until, everyone, to_the_end};
use crate::behind::one_change;
use crate::by_mail;
use crate::code::REMEMBER_ME;
use crate::http::{AT_SIGN_IN, PAGE_TIME, client, emit_later, look, may_enter, settings};
use crate::lost_password::{self, may_have_one, provider, tell};
use crate::new_hash::{self, NewHash};
use crate::registry::Admin;
use crate::reset_link::{HOURS, Keys, Link};
use crate::resource::Values;
use crate::user::{AdminUser, UserChanges};
use crate::users;

/// The page, inside the admin.
pub(crate) const PAGE: &str = "login/new-password";

const DONE: &str = "Your password has been reset. Log in with the new one.";

/// `GET {admin}/login/new-password`: the page. It knows nothing of the link it was opened by.
pub(crate) async fn show() -> laravel::Result<Response> {
    let settings = settings();

    Ok(view(
        "admin::new-password",
        data! {
            name => settings.name.clone(),
            logo => settings.logo.clone(),
            sign_in => settings.sign_in(),
            lost => settings.url(lost_password::PAGE),
            hours => HOURS,
            least => users::MIN_PASSWORD,
        },
    )
    .with_html("look", Html::raw(look(&settings)))
    .into_response())
}

/// What the page's script sends.
#[laravel::input]
#[validate(anyone)]
pub(crate) struct Sent {
    #[serde(default)]
    link: Option<String>,
    /// As JSON text, quotes and all: the framework takes white space off the ends of every value,
    /// and a password may begin with a space.
    #[serde(default)]
    password: Option<String>,
}

/// `POST {admin}/login/new-password/link`: whether the link works, and whose it is. It changes
/// nothing.
pub(crate) async fn look_at<U: AdminUser>(request: Request) -> laravel::Result<Response> {
    let sent = request.parse::<Sent>()?;
    let users = provider::<U>().await?;
    let whose = opened(&*users, sent.link.as_deref()).await?;

    Ok(Json(json!({ "email": whose.map(|(user, _)| user.admin_email()) })).into_response())
}

/// `POST {admin}/login/new-password`: sets the password, and signs nobody in.
pub(crate) async fn set<U: AdminUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let answer_by = answers_until(PAGE_TIME);
    let sent = request.parse::<Sent>()?;
    let users = provider::<U>().await?;
    let Some((user, link)) = opened(&*users, sent.link.as_deref()).await? else {
        return Ok(Json(json!({ "dead": true })).into_response());
    };
    let typed = sent
        .password
        .and_then(|typed| serde_json::from_str::<String>(&typed).ok())
        .unwrap_or_default();
    let password = match users::password(&Values::from([("password".to_owned(), typed)])) {
        Ok(Some(password)) => password,
        Ok(None) => return Ok(wrong("Type a new password.")),
        Err(invalid) => {
            return Ok(wrong(
                invalid
                    .0
                    .values()
                    .next()
                    .map_or("Type another password.", String::as_str),
            ));
        }
    };
    let id = user.auth_id().to_string();
    let (key, from) = (users::key::<U>(&id), client(&request));
    let Some(key) = key else {
        return Ok(Json(json!({ "dead": true })).into_response());
    };
    let person = id.clone();
    let by_link = Room::ByLink { user: id, answer_by };
    let set = to_the_end(by_link, |allowed| async move {
        let keys = Keys::of_the_application()?;
        let change = || async {
            // The account as it is now, and held. Of two that bring one link at one moment, at any
            // copies of the application, the second reads the password the first one set, and its
            // link is dead by that. So is one whose address or roles were changed meanwhile. The
            // application's own way to find its users was asked a moment ago, and isn't asked here:
            // it may be something slow, and a row is held.
            let account = || Ok::<_, laravel::Error>(everyone::<U>()?.filter(U::META.key.eq(key.clone())));
            let Some(user) = Hold::AsItIs.on(account()?).first::<U>().await? else {
                return Ok(None);
            };
            if !keys.opens(&link, Some(&user)) || !may_enter(&user).await {
                return Ok(None);
            }
            new_hash::is_there::<U>(Some(&password))?;
            let (name, email) = (user.admin_name(), user.admin_email());
            user.admin_update(UserChanges {
                name,
                email,
                password: Some(password.clone()),
            })
            .await?;
            // Every session and every cookie that remembers one carries a mark of the password it
            // was opened with, so all of them have just ended.
            let Some(written) = account()?.use_write_connection().first::<U>().await? else {
                return Err(laravel::Error::msg(
                    "an account was not there after its password was set",
                ));
            };
            by_mail::note(&written).await?;

            Ok(Some(written))
        };
        // Of many that bring one link, each of the others stood in line behind the one that used it.
        let mut hash = NewHash::of(Some(&password), !allowed.had_to_wait());
        let set = loop {
            if let Some(set) = hash.at_hand(one_change(&allowed, change)).await? {
                break set;
            }
        };
        let set = set.said(|set, kept| {
            if let Some(written) = set {
                tracing::info!(
                    client = from,
                    user = %written.auth_id().to_string(),
                    kept,
                    "Admin: a user set a new password by a link that was mailed to them"
                );
            }
        })?;
        if let Some(written) = &set {
            let lanes = laravel::resolve::<Admin>().await?.rooms().lanes.clone();
            tell(lanes, written);
            // As the framework's own reset says it, for whoever listens.
            emit_later(written, PasswordReset { user: written.clone() });
        }

        Ok(set.is_some())
    })
    .await?;
    if !set {
        return Ok(Json(json!({ "dead": true })).into_response());
    }

    // Whoever is signed in here as somebody else stays so, and the page says that it is done. With a
    // sign-in page of the application's own, which can't be told what to say, it does too.
    match auth.user().await? {
        Some(other) if other.auth_id().to_string() != person => return Ok(Json(json!({ "to": null })).into_response()),
        // No other browser remembers them by now: each did with the password before.
        Some(them) => {
            request.session()?.invalidate()?;
            emit_later(&them, LoggedOut { user: them.clone() });
        }
        None => {}
    }
    let settings = settings();
    if settings.login.is_some() {
        return Ok(Json(json!({ "to": null })).into_response().without_cookie(REMEMBER_ME));
    }
    request.session()?.flash(AT_SIGN_IN, DONE);

    Ok(Json(json!({ "to": settings.sign_in() }))
        .into_response()
        .without_cookie(REMEMBER_ME))
}

fn wrong(why: &str) -> Response {
    Json(json!({ "wrong": why })).into_response()
}

/// Whose link `secret` is, when it works now. The same is done for one that was never made and for
/// one whose person isn't there.
async fn opened<U: AdminUser>(users: &dyn Provider<U>, secret: Option<&str>) -> laravel::Result<Option<(U, Link)>> {
    let Some(link) = secret.and_then(Link::read) else {
        return Ok(None);
    };
    let user = match users::key::<U>(link.id()) {
        Some(key) => {
            everyone::<U>()?
                .filter(U::META.key.eq(key))
                .use_write_connection()
                .first::<U>()
                .await?
        }
        None => None,
    };
    if !Keys::of_the_application()?.opens(&link, user.as_ref()) {
        return Ok(None);
    }
    let Some(user) = user else {
        return Ok(None);
    };

    Ok(may_have_one(users, &user).await?.then_some((user, link)))
}
