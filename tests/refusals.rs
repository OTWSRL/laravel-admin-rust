//! A change the admin refuses leaves a line that names who tried, bounded for each person.
//!
//! One test, so that nothing else in this binary writes to the log it reads.

mod common;

use common::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::json;

/// The lines that say a change was refused, since the last look.
fn refused() -> Vec<String> {
    logged("a change was refused")
}

async fn delete_user(app: &Application, session: &TestResponse, user: i64) -> TestResponse {
    app.post("/admin/users/bulk")
        .with_cookies_from(session)
        .json(json!({"action": "delete", "ids": [user.to_string()]}))
        .await
}

#[laravel::test(app = create)]
async fn a_refused_change_leaves_a_line_that_names_who_tried(app: Application) -> laravel::Result<()> {
    keep_the_log();
    let ada = account("Ada", true).await?;
    // Uma may delete users on the screen's own word, and doesn't manage: her delete is refused.
    role_with("usermgr", &["access_admin", "list_users", "delete_users"]).await?;
    let uma = account_as("Uma", "usermgr").await?;
    let sam = account_as("Sam", "subscriber").await?;
    // Nia holds no role: she may not enter the admin at all.
    let nia = account("Nia", false).await?;
    let (adas, umas, sams) = (
        enter(&app, "Ada").await,
        enter(&app, "Uma").await,
        enter(&app, "Sam").await,
    );
    refused();

    // The delete of an administrator by someone who doesn't manage.
    delete_user(&app, &umas, ada.id).await.assert_forbidden();
    let lines = refused();
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    assert!(line.contains(&format!("user={} ", uma.id)), "{line}");
    assert!(line.contains("method=POST "), "{line}");
    assert!(line.contains("path=\"/admin/users/bulk\" "), "{line}");
    assert_eq!(named("Ada").await?.id, ada.id, "and nobody was deleted");

    // A screen the person isn't shown.
    app.post("/admin/users")
        .with_cookies_from(&sams)
        .form([("values[name]", "Mallory"), ("values[role]", "administrator")])
        .await
        .assert_forbidden();
    let lines = refused();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(&format!("user={} ", sam.id)), "{}", lines[0]);
    assert!(lines[0].contains("path=\"/admin/users\" "), "{}", lines[0]);

    // Someone signed in who may not enter the admin.
    app.put("/admin/profile")
        .acting_as(&nia)
        .form([("values[name]", "Nia N")])
        .await
        .assert_forbidden();
    let lines = refused();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(&format!("user={} ", nia.id)), "{}", lines[0]);
    assert!(lines[0].contains("path=\"/admin/profile\" "), "{}", lines[0]);

    // What is typed into the address is written as text, with nothing of it read as a line's end.
    let odd = app
        .post("/admin/users%0Auser=1%20forged/bulk")
        .with_cookies_from(&sams)
        .json(json!({"action": "delete", "ids": []}))
        .await;
    assert!(matches!(odd.status().as_u16(), 403 | 404), "{}", odd.status());
    for line in refused() {
        assert!(!line.contains('\n'), "{line:?}");
        assert!(line.contains(&format!("user={} ", sam.id)), "{line}");
    }

    // Nothing is written for a page that is only read, for a guest, or for a change that is made.
    app.get("/admin/users").with_cookies_from(&sams).await;
    app.get("/admin/users/new")
        .with_cookies_from(&umas)
        .await
        .assert_forbidden();
    let guest = app
        .post("/admin/users/bulk")
        .json(json!({"action": "delete", "ids": ["1"]}))
        .await;
    assert_eq!(guest.status().as_u16(), 401);
    let spare = account_as("Spare", "subscriber").await?;
    let made = delete_user(&app, &adas, spare.id).await;
    assert!(matches!(made.status().as_u16(), 302 | 303), "{}", made.status());
    let lines = refused();
    assert!(lines.is_empty(), "{lines:?}");

    // Someone who goes on trying fills ten lines a minute and no more, and uses up nobody
    // else's: the next person's first refusal is written.
    for _ in 0..25 {
        delete_user(&app, &umas, ada.id).await.assert_forbidden();
    }
    let all = logged("refused");
    let lines: Vec<&String> = all
        .iter()
        .filter(|line| line.contains("a change was refused"))
        .collect();
    // One of Uma's ten was written above.
    assert_eq!(lines.len(), 9, "{lines:?}");
    // What came after the tenth is not lost without a word: one line says that more of hers
    // were refused than are written down, once, however many more there were.
    let more: Vec<&String> = all
        .iter()
        .filter(|line| line.contains("more of this person's changes were refused"))
        .collect();
    assert_eq!(more.len(), 1, "{all:?}");
    assert!(more[0].contains(&format!("user={}", uma.id)), "{}", more[0]);
    app.put("/admin/profile")
        .acting_as(&nia)
        .form([("values[name]", "Nia N")])
        .await
        .assert_forbidden();
    assert_eq!(refused().len(), 1, "another person's refusals are counted apart");

    Ok(())
}
