//! The Profile screen: a person's own name, address and password.

mod common;

use common::*;
use laravel::model::update;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR, SUBSCRIBER};
use serde_json::{Value, json};
use spatie_permission::HasRoles;

const PROFILE: &str = "/admin/profile";

/// A password as the page sends it: a JSON string, so that nothing trims it on the way.
fn typed(password: &str) -> String {
    if password.is_empty() {
        String::new()
    } else {
        serde_json::to_string(password).unwrap()
    }
}

/// The form as the page sends it. With a new password it carries the current one, which is the
/// test accounts' own unless a test says otherwise.
fn form(name: &str, email: &str, password: &str) -> Vec<(&'static str, String)> {
    let current = if password.is_empty() { "" } else { PASSWORD };

    vec![
        ("values[name]", name.to_owned()),
        ("values[email]", email.to_owned()),
        ("values[current_password]", typed(current)),
        ("values[password]", typed(password)),
    ]
}

/// The same form with another answer to "your current password".
fn with_current(mut form: Vec<(&'static str, String)>, current: &str) -> Vec<(&'static str, String)> {
    form.retain(|(key, _)| *key != "values[current_password]");
    form.push(("values[current_password]", typed(current)));

    form
}

async fn save(app: &Application, session: &TestResponse, form: Vec<(&'static str, String)>) -> TestResponse {
    let saved = app.put(PROFILE).with_cookies_from(session).form(form).await;
    saved.assert_redirect_to(PROFILE);

    saved
}

/// What the form came back with: its messages by field, and the notice above it.
async fn answer(app: &Application, saved: &TestResponse) -> (Value, Value) {
    let page = inertia(app, saved, PROFILE).await;

    (
        page["props"]["errors"].clone(),
        page["props"]["admin"]["notice"].clone(),
    )
}

const UPDATED: &str = "Profile updated.";

/// Everything about every account that a save could touch.
async fn everyone() -> laravel::Result<Value> {
    let mut all = Vec::new();
    for account in Account::query().order_by(Account::id.asc()).get().await? {
        all.push(json!([
            account.id,
            account.name,
            account.email,
            account.password.as_str(),
            account.staff,
            account.get_role_names().await?,
            account.get_permission_names().await?,
        ]));
    }

    Ok(Value::Array(all))
}

#[laravel::test(app = create)]
async fn everyone_who_may_enter_edits_their_own_account_and_no_other(app: Application) -> laravel::Result<()> {
    let ada = account("Ada", true).await?;
    let sub = account_as("Sub", SUBSCRIBER).await?;
    let out = account("Out", false).await?;
    let session = enter(&app, "Sub").await;

    // The form: the three fields that say who someone is, and where it is saved to.
    let page = inertia(&app, &session, PROFILE).await;
    assert_eq!(page["component"], "Edit");
    let keys: Vec<&str> = page["props"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["name", "email", "current_password", "password"]);
    // The address is shown, and isn't hers to change here.
    assert_eq!(page["props"]["fields"][1]["disabled"], true);
    assert_eq!(
        page["props"]["values"],
        json!({ "name": "Sub", "email": "sub@example.test", "current_password": "", "password": "" })
    );
    assert_eq!(page["props"]["action"], PROFILE);
    assert_eq!(page["props"]["id"], sub.id.to_string());
    assert!(
        !page.to_string().contains(sub.password.as_str()),
        "the stored hash stays on the server"
    );

    // A new name, with everything else a form could claim: another address, a role, another
    // person's id, a field the application's users have and the form doesn't.
    let before = everyone().await?;
    let mut claimed = form("  Sub Marine ", "sub.marine@example.test", "");
    for (key, value) in [
        ("values[role]", ADMINISTRATOR),
        ("values[staff]", "1"),
        ("values[remove_direct_grants]", "1"),
        ("values[id]", "1"),
        ("id", "1"),
        ("role", ADMINISTRATOR),
    ] {
        claimed.push((key, value.to_owned()));
    }
    let saved = save(&app, &session, claimed).await;
    assert_eq!(
        answer(&app, &saved).await,
        (json!({}), json!({ "kind": "success", "message": UPDATED }))
    );
    let after = everyone().await?;
    let mine = named("Sub Marine").await?;
    assert_eq!(mine.id, sub.id);
    assert_eq!(
        mine.email, "sub@example.test",
        "the address is a manager's to change, on the Users screen"
    );
    assert_eq!(mine.get_role_names().await?, [SUBSCRIBER]);
    assert!(!mine.staff);
    assert_eq!(
        mine.password.as_str(),
        sub.password.as_str(),
        "an empty password keeps the one there is"
    );
    // Nobody else's row moved.
    for (was, is) in before.as_array().unwrap().iter().zip(after.as_array().unwrap()) {
        if was[0] != json!(sub.id) {
            assert_eq!(was, is);
        }
    }
    assert_eq!(named("Ada").await?.id, ada.id);

    // A guest is sent to sign in, and someone who may not enter the admin has no profile in it.
    app.get(PROFILE).await.assert_redirect_to("/admin/login");
    app.put(PROFILE)
        .form(form("Nobody", "nobody@example.test", ""))
        .await
        .assert_redirect_to("/admin/login");
    app.get(PROFILE).acting_as(&out).await.assert_forbidden();
    app.put(PROFILE)
        .acting_as(&out)
        .form(form("Inside", "out@example.test", ""))
        .await
        .assert_forbidden();
    assert_eq!(named("Out").await?.name, "Out");
    // A change from another site is refused, as on every admin route.
    app.put(PROFILE)
        .with_cookies_from(&session)
        .header("origin", "https://evil.example")
        .header("sec-fetch-site", "cross-site")
        .form(form("Mallory", "mallory@example.test", ""))
        .await
        .assert_forbidden();
    assert_eq!(named("Sub Marine").await?.id, sub.id);

    Ok(())
}

#[laravel::test(app = create)]
async fn a_new_password_is_theirs_at_once_and_ends_their_other_sessions(app: Application) -> laravel::Result<()> {
    // Someone else is there first, so that "signed in again" can be asked as whom.
    account("Ada", true).await?;
    let eve = account_as("Eve", EDITOR).await?;
    let (here, elsewhere) = (enter(&app, "Eve").await, enter(&app, "Eve").await);
    // A browser that asked to be remembered, somewhere else again.
    let remembered = app
        .post("/admin/login")
        .form([
            ("email", "eve@example.test"),
            ("password", PASSWORD),
            ("remember", "true"),
        ])
        .await;
    remembered.assert_authenticated_as(&eve);
    let new = "a password of her own";

    let saved = save(&app, &here, form("Eve", "eve@example.test", new)).await;
    assert_eq!(
        answer(&app, &saved).await,
        (json!({}), json!({ "kind": "success", "message": UPDATED }))
    );
    let after = named("Eve").await?;
    assert_ne!(after.password.as_str(), eve.password.as_str());
    assert!(!after.password.as_str().contains(new), "the password is stored hashed");

    // She stays signed in where she set it, as herself and nobody else, and has typed her
    // password as far as the admin goes.
    app.get("/admin").with_cookies_from(&saved).await.assert_ok();
    let hers = inertia(&app, &saved, PROFILE).await;
    assert_eq!(hers["props"]["values"]["email"], "eve@example.test");
    assert_eq!(hers["props"]["admin"]["user"]["name"], "Eve");
    // The sessions the old password opened elsewhere are over, and a remember cookie from
    // before opens no new one.
    for other in [&elsewhere, &remembered] {
        app.get("/admin")
            .with_cookies_from(other)
            .await
            .assert_redirect_to("/admin/login");
    }
    // The old password signs nobody in, and the new one does.
    app.post("/admin/login")
        .from("/admin/login")
        .form([("email", "eve@example.test"), ("password", PASSWORD)])
        .await
        .assert_guest();
    app.post("/admin/login")
        .form([("email", "eve@example.test"), ("password", new)])
        .await
        .assert_redirect_to("/admin")
        .assert_authenticated_as(&after);

    Ok(())
}

/// The Users screen and the Profile are two doors to one account. What one refuses of a name or
/// a password, the other refuses, in the same words.
#[laravel::test(app = create)]
async fn the_profile_takes_what_the_users_screen_takes_and_nothing_more(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let eve = account_as("Eve", EDITOR).await?;
    let session = enter(&app, "Eve").await;
    let long = "é".repeat(37);

    for (name, password, field, message) in [
        ("", "", "name", "Name is required."),
        ("Eve", "short", "password", "Password must be at least 8 characters."),
        ("Eve", "        ", "password", "A password can't be spaces alone."),
        (
            "Eve",
            long.as_str(),
            "password",
            "Password can be at most 72 bytes, which is fewer characters when they aren't plain letters.",
        ),
        (
            "Eve\u{202E}",
            "",
            "name",
            "Name has characters that change the direction text is read in, which can't be used.",
        ),
    ] {
        let saved = save(&app, &session, form(name, "eve@example.test", password)).await;
        let (errors, notice) = answer(&app, &saved).await;
        assert_eq!(errors, json!({ field: message }), "{name:?} {password:?}");
        assert_eq!(notice, Value::Null);
        let after = named("Eve").await?;
        assert_eq!(
            (after.name.as_str(), after.password.as_str()),
            ("Eve", eve.password.as_str())
        );
    }
    // A password posted as plain text is one the server can't be sure it read whole.
    let mut bare = form("Eve", "eve@example.test", "");
    bare.retain(|(key, _)| *key != "values[password]");
    bare.push(("values[password]", "  not as the page sends it  ".to_owned()));
    let saved = save(&app, &session, bare).await;
    assert_eq!(
        answer(&app, &saved).await.0,
        json!({ "password": "Password can't be read. Type it again." })
    );
    assert_eq!(named("Eve").await?.password.as_str(), eve.password.as_str());

    // An address the application stored its own way stays as it is through a save. The admin's
    // sign-in doesn't take such an address, so she comes signed in by the application's own.
    let mut stored = named("Eve").await?;
    update!(stored {
        email: "Evé@Example.test"
    })
    .await?;
    let typed_now = json!({ "admin.confirmed_at": laravel::now().timestamp().as_second() });
    app.put(PROFILE)
        .acting_as(&stored)
        .with_session(typed_now)
        .form(form("Eve Again", "anything@example.test", ""))
        .await
        .assert_redirect_to(PROFILE);
    assert_eq!(named("Eve Again").await?.email, "Evé@Example.test");

    Ok(())
}

#[laravel::test(app = create)]
async fn the_profile_asks_for_the_password_as_the_users_screen_does(app: Application) -> laravel::Result<()> {
    let eve = account_as("Eve", EDITOR).await?;
    let session = enter(&app, "Eve").await;
    app.travel(16.minutes());

    // An open session alone neither shows the form nor changes the account.
    app.get(PROFILE)
        .with_cookies_from(&session)
        .await
        .assert_redirect_to("/admin/confirm");
    app.put(PROFILE)
        .with_cookies_from(&session)
        .form(form("Mallory", "mallory@evil.test", "a password of mine"))
        .await
        .assert_redirect_to("/admin/confirm");
    let after = named("Eve").await?;
    assert_eq!(
        (after.email.as_str(), after.password.as_str()),
        (eve.email.as_str(), eve.password.as_str())
    );
    app.get(PROFILE)
        .acting_as(&eve)
        .await
        .assert_redirect_to("/admin/confirm");
    // Typed, the password leads back to the profile.
    app.post("/admin/confirm")
        .with_cookies_from(&session)
        .form([("password", PASSWORD)])
        .await
        .assert_redirect_to(PROFILE);
    app.get(PROFILE).with_cookies_from(&session).await.assert_ok();

    Ok(())
}

#[laravel::test(app = create)]
async fn a_profile_form_opened_before_a_change_elsewhere_saves_nothing(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let eve = account_as("Eve", EDITOR).await?;
    let (hers, adas) = (enter(&app, "Eve").await, enter(&app, "Ada").await);
    let drawn = inertia(&app, &hers, PROFILE).await["props"]["seen"]
        .as_str()
        .expect("the form says what it shows")
        .to_owned();

    // An administrator corrects her address on the Users screen. Her open form still shows the
    // old one, and saved as it stands would put it back.
    let users_form = [
        ("values[name]", "Eve".to_owned()),
        ("values[email]", "eve.new@example.test".to_owned()),
        ("values[password]", String::new()),
        ("values[role]", EDITOR.to_owned()),
    ];
    app.put(format!("/admin/users/{}/edit", eve.id))
        .with_cookies_from(&adas)
        .form(users_form)
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", eve.id));
    let mut stale = form("Eve Evans", "eve@example.test", "");
    stale.push(("seen", drawn.clone()));
    let saved = save(&app, &hers, stale).await;
    let page = inertia(&app, &saved, PROFILE).await;
    assert_eq!(
        page["props"]["admin"]["notice"],
        json!({
            "kind": "error",
            "message": "Profile was changed after this form was opened, so nothing was saved. The form shows it as it \
                        is now: make your change again.",
        })
    );
    let after = named("Eve").await?;
    assert_eq!(after.email, "eve.new@example.test");
    assert_eq!(page["props"]["values"]["email"], "eve.new@example.test");
    // From the form as it is now, her change is taken.
    let fresh = page["props"]["seen"].as_str().unwrap().to_owned();
    assert_ne!(fresh, drawn);
    let mut again = form("Eve Evans", "eve.new@example.test", "");
    again.push(("seen", fresh));
    let saved = save(&app, &hers, again).await;
    assert_eq!(answer(&app, &saved).await.1["message"], UPDATED);
    assert_eq!(named("Eve Evans").await?.id, eve.id);

    Ok(())
}

/// A new password makes whoever sets it the account's owner for good, so it takes the current
/// one, typed on the same form. A session alone, however lately its password was typed, sets none.
#[laravel::test(app = create)]
async fn a_new_password_takes_the_current_one(app: Application) -> laravel::Result<()> {
    let eve = account_as("Eve", EDITOR).await?;
    let session = enter(&app, "Eve").await;
    let new = "a password of her own";
    let unchanged = async || named("Eve").await.map(|after| after.password.as_str().to_owned());

    // Without it, and with a wrong one: the name on the same form isn't saved either.
    let saved = save(
        &app,
        &session,
        with_current(form("Evelyn", "eve@example.test", new), ""),
    )
    .await;
    assert_eq!(
        answer(&app, &saved).await.0,
        json!({ "current_password": "Type your current password to set a new one." })
    );
    let saved = save(
        &app,
        &session,
        with_current(form("Evelyn", "eve@example.test", new), "not her password"),
    )
    .await;
    assert_eq!(
        answer(&app, &saved).await.0,
        json!({ "current_password": "That isn't your password." })
    );
    assert_eq!(unchanged().await?, eve.password.as_str());
    assert_eq!(named("Eve").await?.id, eve.id, "the name was left too");
    // A name alone needs none.
    let saved = save(&app, &session, form("Evelyn", "eve@example.test", "")).await;
    assert_eq!(answer(&app, &saved).await.1["message"], UPDATED);
    // With it, the new password is set.
    let saved = save(&app, &session, form("Evelyn", "eve@example.test", new)).await;
    assert_eq!(answer(&app, &saved).await.1["message"], UPDATED);
    assert_ne!(unchanged_of("Evelyn").await?, eve.password.as_str());

    Ok(())
}

async fn unchanged_of(name: &str) -> laravel::Result<String> {
    Ok(named(name).await?.password.as_str().to_owned())
}

/// A current password typed here is a try at the account's password like any other: counted with
/// the confirmation's and the sign-in page's, before it is looked at. Past the fifth in a minute
/// not even the right one is looked at, and nobody is signed out for it.
#[laravel::test(app = create)]
async fn a_current_password_is_a_try_like_any_other(app: Application) -> laravel::Result<()> {
    let eve = account_as("Eve", EDITOR).await?;
    let (one, other) = (enter(&app, "Eve").await, enter(&app, "Eve").await);
    let guess = || with_current(form("Eve", "eve@example.test", "a password of mine"), "a guess");
    let wrong = json!({ "current_password": "That isn't your password." });

    // Two on the Profile and two at the confirmation, from two sessions, and one more.
    for session in [&one, &other] {
        let saved = save(&app, session, guess()).await;
        assert_eq!(answer(&app, &saved).await.0, wrong);
        app.post("/admin/confirm")
            .from("/admin/confirm")
            .with_cookies_from(session)
            .form([("password", "another guess")])
            .await
            .assert_redirect_to("/admin/confirm");
    }
    let saved = save(&app, &one, guess()).await;
    assert_eq!(answer(&app, &saved).await.0, wrong);
    // The sixth carries the right current password, and is not looked at: nothing is set.
    let sixth = save(&app, &one, form("Eve", "eve@example.test", "a password of her own")).await;
    assert_eq!(
        answer(&app, &sixth).await.0,
        json!({ "current_password": "Too many login attempts. Please try again in a minute." })
    );
    assert_eq!(named("Eve").await?.password.as_str(), eve.password.as_str());
    // Both sessions are hers still.
    for session in [&one, &other] {
        app.get("/admin").with_cookies_from(session).await.assert_ok();
    }
    // A minute on, the same save is taken.
    app.travel(61.seconds());
    let saved = save(&app, &one, form("Eve", "eve@example.test", "a password of her own")).await;
    assert_eq!(answer(&app, &saved).await.1["message"], UPDATED);
    assert_ne!(named("Eve").await?.password.as_str(), eve.password.as_str());

    Ok(())
}

/// The current password is compared with the one stored and held to nothing else: one that an
/// application set by rules of its own, with a character the admin wouldn't take in a new one,
/// is typed here as it is typed at sign-in.
#[laravel::test(app = create)]
async fn a_current_password_is_taken_as_it_was_typed(app: Application) -> laravel::Result<()> {
    let odd = "tab\tand space ";
    let mut eve = account_as("Eve", EDITOR).await?;
    update!(eve {
        password: laravel::hash::make(odd).await?
    })
    .await?;
    let session = app
        .post("/admin/login")
        .form([("email", "eve@example.test"), ("password", odd)])
        .await;
    session.assert_authenticated();

    let saved = save(
        &app,
        &session,
        with_current(form("Eve", "eve@example.test", "a password of her own"), odd),
    )
    .await;
    assert_eq!(
        answer(&app, &saved).await,
        (json!({}), json!({ "kind": "success", "message": UPDATED }))
    );
    // One that isn't the page's JSON string is not guessed at.
    let mut bare = form("Eve", "eve@example.test", "another of her own");
    bare.retain(|(key, _)| *key != "values[current_password]");
    bare.push(("values[current_password]", "not as the page sends it".to_owned()));
    let saved = save(&app, &saved, bare).await;
    assert_eq!(
        answer(&app, &saved).await.0,
        json!({ "current_password": "Current password can't be read. Type it again." })
    );

    Ok(())
}

/// A password reset is how a session is taken from whoever holds it. A save that was let in as
/// the account before the reset, and gets to the account after it, sets nothing back: not the
/// password, and not a name.
#[laravel::test(app = create)]
async fn a_save_let_in_before_a_password_reset_changes_nothing_after_it(app: Application) -> laravel::Result<()> {
    account("Ada", true).await?;
    let before = account_as("Eve", EDITOR).await?;
    let adas = enter(&app, "Ada").await;
    let typed_lately = json!({ "admin.confirmed_at": laravel::now().timestamp().as_second() });

    // A manager resets her password, on the Users screen.
    let users_form = [
        ("values[name]", "Eve".to_owned()),
        ("values[email]", "eve@example.test".to_owned()),
        ("values[password]", typed("set by the manager")),
        ("values[role]", EDITOR.to_owned()),
    ];
    app.put(format!("/admin/users/{}/edit", before.id))
        .with_cookies_from(&adas)
        .form(users_form)
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", before.id));
    let reset = named("Eve").await?;
    assert_ne!(reset.password.as_str(), before.password.as_str());

    // A request that was let in as the account as it was before the reset.
    for sent in [
        form("Eve the holder", "eve@example.test", "the holder's own"),
        form("Eve the holder", "eve@example.test", ""),
    ] {
        app.put(PROFILE)
            .acting_as(&before)
            .with_session(typed_lately.clone())
            .form(sent)
            .await
            .assert_forbidden();
        let after = named("Eve").await?;
        assert_eq!(after.password.as_str(), reset.password.as_str());
        assert_eq!(after.name, "Eve");
    }
    // The manager's password is the one that signs in.
    app.post("/admin/login")
        .form([("email", "eve@example.test"), ("password", "set by the manager")])
        .await
        .assert_authenticated_as(&reset);

    Ok(())
}

/// The same for a manager's own save on the Users screen, and for everything else a manager
/// changes: let in before their password was reset, they change nothing after it.
#[laravel::test(app = create)]
async fn a_manager_let_in_before_their_password_was_reset_changes_nothing_after_it(
    app: Application,
) -> laravel::Result<()> {
    let before = account("Ada", true).await?;
    account("Dan", true).await?;
    let bob = account_as("Bob", EDITOR).await?;
    let dans = enter(&app, "Dan").await;
    let typed_lately = json!({ "admin.confirmed_at": laravel::now().timestamp().as_second() });

    // Another manager resets Ada's password.
    let reset_form = |name: &str, password: &str, role: &str| {
        vec![
            ("values[name]", name.to_owned()),
            ("values[email]", format!("{}@example.test", name.to_lowercase())),
            ("values[password]", typed(password)),
            ("values[role]", role.to_owned()),
        ]
    };
    app.put(format!("/admin/users/{}/edit", before.id))
        .with_cookies_from(&dans)
        .form(reset_form("Ada", "set by another manager", ADMINISTRATOR))
        .await
        .assert_redirect_to(format!("/admin/users/{}/edit", before.id));
    let reset = named("Ada").await?;

    // Requests that were let in as Ada before that: her own password, another user's role.
    let mut own = reset_form("Ada", "the holder's own", ADMINISTRATOR);
    own.retain(|(key, _)| *key != "values[role]");
    app.put(format!("/admin/users/{}/edit", before.id))
        .acting_as(&before)
        .with_session(typed_lately.clone())
        .form(own)
        .await
        .assert_forbidden();
    app.put(format!("/admin/users/{}/edit", bob.id))
        .acting_as(&before)
        .with_session(typed_lately)
        .form(reset_form("Bob", "", ADMINISTRATOR))
        .await
        .assert_forbidden();
    assert_eq!(named("Ada").await?.password.as_str(), reset.password.as_str());
    assert_eq!(named("Bob").await?.get_role_names().await?, [EDITOR]);

    Ok(())
}
