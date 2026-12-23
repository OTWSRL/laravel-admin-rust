//! The record of what was changed: every change to a user or a role leaves a line in the log,
//! also when the client that asked for it has gone before the answer.

mod common;

use std::future::{Future, IntoFuture, poll_fn};
use std::pin::pin;
use std::task::Poll;

use common::*;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use otwdesign_admin::capability::{ADMINISTRATOR, EDITOR};

fn typed(password: &str) -> String {
    serde_json::to_string(password).unwrap()
}

fn user_form(name: &str, email: &str, password: &str, role: &str) -> Vec<(&'static str, String)> {
    let password = if password.is_empty() {
        String::new()
    } else {
        typed(password)
    };

    vec![
        ("values[name]", name.to_owned()),
        ("values[email]", email.to_owned()),
        ("values[password]", password),
        ("values[role]", role.to_owned()),
    ]
}

/// Sends a request and leaves after it has been waited on `waits` times, as a client that hangs
/// up does: the framework stops the handler where it stands. `None` when it was cut.
async fn cut_after<F: Future>(waits: usize, request: F) -> Option<F::Output> {
    let mut request = pin!(request);
    let mut left = waits;

    poll_fn(|context| {
        if let Poll::Ready(answer) = request.as_mut().poll(context) {
            return Poll::Ready(Some(answer));
        }
        if left == 0 {
            return Poll::Ready(None);
        }
        left -= 1;

        Poll::Pending
    })
    .await
}

/// Sends a request and leaves at the moment its change is on its way: the first time the request
/// has to wait while the admin says a change is being made. That is the cut that matters, the
/// one a client could use to change something and leave no line. The admin says when a change
/// is on its way, so nothing here guesses after how many waits that is: on a busy machine it is
/// not the same twice. `None` when it was cut.
async fn cut_on_its_way<F: Future>(admin: &otwdesign_admin::Admin, request: F) -> Option<F::Output> {
    let mut request = pin!(request);

    poll_fn(|context| {
        if let Poll::Ready(answer) = request.as_mut().poll(context) {
            return Poll::Ready(Some(answer));
        }
        if admin.changes_on_their_way() > 0 {
            return Poll::Ready(None);
        }

        Poll::Pending
    })
    .await
}

/// Waits for a change that is on its way to end, and says whether it was made and how often its
/// line was logged. A change that a cut request began goes on as a task of its own, its line
/// with it; the admin says how many such changes are on their way, so nothing here guesses how
/// long one takes on a busy machine.
async fn line_after(what: &str, changed: impl AsyncFn() -> laravel::Result<bool>) -> laravel::Result<(bool, usize)> {
    let admin = laravel::resolve::<otwdesign_admin::Admin>().await?;
    for _ in 0..12_000 {
        laravel::task::sleep(5.milliseconds()).await;
        if admin.changes_on_their_way() == 0 {
            break;
        }
    }
    assert_eq!(
        admin.changes_on_their_way(),
        0,
        "a change was still on its way after a minute"
    );

    Ok((changed().await?, logged(what).len()))
}

/// A client that leaves: the save is cut after one wait, after two, and so on until one is let
/// through. Wherever it was cut, the change was made and logged, or not made at all. Then two
/// more are cut at the moment their change is on its way: each of those is made and logged all
/// the same. Returns how many saves were made and how many were cut.
///
/// Each save has a name of its own, the tag and a number below [`SPARE`].
async fn cut_everywhere(
    what: &str,
    tag: &str,
    send: impl Fn(String) -> laravel::testing::TestRequest,
    holds: impl AsyncFn(String) -> laravel::Result<bool>,
) -> laravel::Result<(usize, usize)> {
    let admin = laravel::resolve::<otwdesign_admin::Admin>().await?;
    let (mut made, mut left) = (0, 0);
    let mut number = 0;
    // What became of a save that was cut or answered: made and logged, or neither.
    let after = async |how: &str, name: String, answered: bool| -> laravel::Result<bool> {
        let (changed, lines) = line_after(what, async || holds(name.clone()).await).await?;
        assert_eq!(
            usize::from(changed),
            lines,
            "{how}: changed {changed}, logged {lines} times ({what})"
        );
        if answered {
            assert!(changed, "a save that was answered was made");
        }

        Ok(changed)
    };
    let mut was_answered = false;
    for waits in 0..SPARE - 10 {
        // A name no other save here gives, so that it says this save was made.
        let name = format!("{tag}-{number}");
        number += 1;
        let answered = cut_after(waits, send(name.clone()).into_future()).await.is_some();
        let changed = after(&format!("cut after {waits} waits"), name, answered).await?;
        made += usize::from(changed);
        left += usize::from(!answered);
        if answered {
            was_answered = true;
            break;
        }
    }
    assert!(was_answered, "the save was never answered ({what})");
    for _ in 0..2 {
        let name = format!("{tag}-{number}");
        number += 1;
        let answered = cut_on_its_way(&admin, send(name.clone()).into_future()).await.is_some();
        assert!(
            !answered,
            "the save was answered before it ever waited for its change ({what})"
        );
        let changed = after("cut while its change was on its way", name, false).await?;
        assert!(
            changed,
            "a change that was on its way when its client left was made ({what})"
        );
        made += 1;
        left += 1;
    }

    Ok((made, left))
}

/// How many users and roles are made to be deleted, one for each cut of a deletion.
const SPARE: usize = 60;

/// One test for the whole file: the log is the process's, and lines are told apart by when they
/// were written.
#[laravel::test(app = create)]
async fn every_change_leaves_its_line_and_a_client_that_leaves_cannot_take_it_away(
    app: Application,
) -> laravel::Result<()> {
    keep_the_log();
    let ada = account("Ada", true).await?;
    let bob = account_as("Bob", EDITOR).await?;
    let adas = enter(&app, "Ada").await;
    let bobs = enter(&app, "Bob").await;
    logged("");

    // Each change says who made it and to whom or what.
    let by_ada = format!("actor={} ", ada.id);
    let added = app
        .post("/admin/users")
        .with_cookies_from(&adas)
        .form(user_form("Cy", "cy@example.test", "a password for cy", EDITOR))
        .await;
    added.assert_redirect();
    let cy = named("Cy").await?;
    let line = logged("a user was added");
    assert_eq!(line.len(), 1, "{line:?}");
    assert!(
        line[0].contains(&by_ada) && line[0].contains(&format!("user={} ", cy.id)),
        "{line:?}"
    );

    let cys = format!("/admin/users/{}/edit", cy.id);
    app.put(&cys)
        .with_cookies_from(&adas)
        .form(user_form("Cy", "cy@example.test", "another for cy", ADMINISTRATOR))
        .await
        .assert_redirect_to(&cys);
    let line = logged("a user was changed");
    assert_eq!(line.len(), 1, "{line:?}");
    for part in [
        &by_ada,
        &format!("user={} ", cy.id),
        "password_changed=true",
        "role_changed=true",
    ] {
        assert!(line[0].contains(part), "{part} in {line:?}");
    }

    app.post("/admin/users/bulk")
        .with_cookies_from(&adas)
        .form([("action", "delete".to_owned()), ("ids[]", cy.id.to_string())])
        .await
        .assert_redirect();
    let line = logged("a user was deleted");
    assert_eq!(line.len(), 1, "{line:?}");
    assert!(
        line[0].contains(&by_ada) && line[0].contains(&format!("user={} ", cy.id)),
        "{line:?}"
    );

    app.post("/admin/roles")
        .with_cookies_from(&adas)
        .form([("values[name]", "support"), ("values[can_access_admin]", "1")])
        .await
        .assert_redirect();
    let line = logged("a role was added");
    assert_eq!(line.len(), 1, "{line:?}");
    let role = line[0]
        .split_whitespace()
        .find_map(|part| part.strip_prefix("role="))
        .expect("the line names the role")
        .to_owned();
    let roles = format!("/admin/roles/{role}/edit");
    app.put(&roles)
        .with_cookies_from(&adas)
        .form([
            ("values[name]", "support"),
            ("values[can_access_admin]", "1"),
            ("values[can_list_packages]", "1"),
        ])
        .await
        .assert_redirect_to(&roles);
    let line = logged("a role was changed");
    assert_eq!(line.len(), 1, "{line:?}");
    assert!(line[0].contains(&by_ada) && line[0].contains("given=1"), "{line:?}");

    role_with("temporary", &["access_admin"]).await?;
    let temporary = laravel::resolve::<spatie_permission::PermissionRegistrar>()
        .await?
        .find_role("temporary", "web", None)
        .await?
        .id;
    logged("");
    app.post("/admin/roles/bulk")
        .with_cookies_from(&adas)
        .form([("action", "delete".to_owned()), ("ids[]", temporary.to_string())])
        .await
        .assert_redirect();
    let line = logged("a role was deleted");
    assert_eq!(line.len(), 1, "{line:?}");
    assert!(
        line[0].contains(&by_ada) && line[0].contains(&format!("role={temporary} ")),
        "{line:?}"
    );

    app.put("/admin/profile")
        .with_cookies_from(&bobs)
        .form([("values[name]", "Bobby"), ("values[password]", "")])
        .await
        .assert_redirect_to("/admin/profile");
    let line = logged("changed their own profile");
    assert_eq!(line.len(), 1, "{line:?}");
    assert!(line[0].contains(&format!("user={} ", bob.id)), "{line:?}");
    assert!(line[0].contains("password_changed=false"), "{line:?}");
    // A new password is said to be one.
    let dee = account_as("Dee", EDITOR).await?;
    let dees = enter(&app, "Dee").await;
    logged("");
    app.put("/admin/profile")
        .with_cookies_from(&dees)
        .form([
            ("values[name]", "Dee".to_owned()),
            ("values[current_password]", typed(PASSWORD)),
            ("values[password]", typed("a password of her own")),
        ])
        .await
        .assert_redirect_to("/admin/profile");
    let line = logged("changed their own profile");
    assert_eq!(line.len(), 1, "{line:?}");
    assert!(
        line[0].contains(&format!("user={} ", dee.id)) && line[0].contains("password_changed=true"),
        "{line:?}"
    );

    // A client that leaves, wherever in the save it does. On a database server this can't be asked
    // of a test's application: a query cut before its answer makes the framework throw away the
    // test's connection and everything the test wrote. There a real client hangs up on a real
    // server, in tests/concurrency.py.
    if on_a_server() {
        return Ok(());
    }
    let own = cut_everywhere(
        "changed their own profile",
        "own",
        |name| {
            app.put("/admin/profile")
                .with_cookies_from(&bobs)
                .form([("values[name]", name), ("values[password]", String::new())])
        },
        async |name| Ok(Account::query().find(bob.id).await?.is_some_and(|bob| bob.name == name)),
    )
    .await?;
    let user = cut_everywhere(
        "a user was changed",
        "renamed",
        |name| {
            app.put(format!("/admin/users/{}/edit", bob.id))
                .with_cookies_from(&adas)
                .form(user_form(&name, "bob@example.test", "", EDITOR))
        },
        async |name| Ok(Account::query().find(bob.id).await?.is_some_and(|bob| bob.name == name)),
    )
    .await?;
    let role = cut_everywhere(
        "a role was changed",
        "changed",
        |name| {
            app.put(&roles)
                .with_cookies_from(&adas)
                .form([("values[name]", name), ("values[can_access_admin]", "1".to_owned())])
        },
        async |name| Ok(held_by_role(&name).await.is_ok()),
    )
    .await?;
    let user_added = cut_everywhere(
        "a user was added",
        "added",
        |name| {
            let email = format!("{name}@example.test");
            app.post("/admin/users").with_cookies_from(&adas).form(user_form(
                &name,
                &email,
                "a password for them",
                EDITOR,
            ))
        },
        async |name| Ok(Account::query().filter(Account::name.eq(name)).first().await?.is_some()),
    )
    .await?;
    let role_added = cut_everywhere(
        "a role was added",
        "made",
        |name| {
            app.post("/admin/roles")
                .with_cookies_from(&adas)
                .form([("values[name]", name), ("values[can_access_admin]", "1".to_owned())])
        },
        async |name| Ok(held_by_role(&name).await.is_ok()),
    )
    .await?;
    // Something to delete for each cut: the sweep ends long before these run out.
    let registrar = laravel::resolve::<spatie_permission::PermissionRegistrar>().await?;
    let mut going = std::collections::BTreeMap::new();
    for number in 0..SPARE {
        let (user, role) = (format!("leaving-{number}"), format!("going-{number}"));
        let account = account_as(&user, EDITOR).await?;
        role_with(&role, &["access_admin"]).await?;
        going.insert(user, account.id);
        going.insert(role.clone(), registrar.find_role(role.as_str(), "web", None).await?.id);
    }
    logged("");
    let user_deleted = cut_everywhere(
        "a user was deleted",
        "leaving",
        |name| {
            app.post("/admin/users/bulk")
                .with_cookies_from(&adas)
                .form([("action", "delete".to_owned()), ("ids[]", going[&name].to_string())])
        },
        async |name| Ok(Account::query().find(going[&name]).await?.is_none()),
    )
    .await?;
    let role_deleted = cut_everywhere(
        "a role was deleted",
        "going",
        |name| {
            app.post("/admin/roles/bulk")
                .with_cookies_from(&adas)
                .form([("action", "delete".to_owned()), ("ids[]", going[&name].to_string())])
        },
        async |name| Ok(held_by_role(&name).await.is_err()),
    )
    .await?;
    // The saves were cut, and some of the cut ones were made all the same: the ones a client
    // could otherwise have made without a line.
    for (what, (made, left)) in [
        ("profile", own),
        ("user", user),
        ("role", role),
        ("user added", user_added),
        ("role added", role_added),
        ("user deleted", user_deleted),
        ("role deleted", role_deleted),
    ] {
        assert!(left > 2, "{what}: {left} saves were cut");
        assert!(made > 2, "{what}: {made} saves were made, one of them the answered one");
    }

    Ok(())
}
